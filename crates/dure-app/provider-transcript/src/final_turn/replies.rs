//! Read back only as far as the completion before the oldest waiting
//! message. A message may have steered a turn that started much earlier.
use std::collections::VecDeque;

use super::{FOLLOWED, FinalTurn, TypedMessage, ended, read_for_reply, timestamp};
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
    typed: Option<TypedMessage>,
    earlier: impl Fn(&str) -> bool,
) -> Result<ReplyHistory, String> {
    if !matches!(provider, "claude" | "codex") {
        // Keep branch selection and provider-specific timeline semantics.
        return read_for_reply(roots, provider, conversation, initial, typed)
            .map(ReplyHistory::latest);
    }
    let path = conversation_path(roots, provider, conversation)?;
    let (parse, _) = provider_parsers(provider)?;
    FOLLOWED.history(&path, provider, parse, initial, typed, Some(&earlier))
}

impl ReplyHistory {
    pub(super) fn latest(turn: Option<FinalTurn>) -> Self {
        Self {
            turns: turn.into_iter().collect(),
            limited: false,
            preceding: None,
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Finished {
    turns: VecDeque<FinalTurn>,
    output: usize,
    limited: bool,
    preceding: Option<String>,
}

impl Finished {
    pub(super) fn new(limited: bool, preceding: Option<String>) -> Self {
        Self {
            limited,
            preceding,
            ..Self::default()
        }
    }

    pub(super) fn covers(&self, earlier: &dyn Fn(&str) -> bool) -> bool {
        self.preceding.as_deref().is_none_or(earlier)
    }

    // As posts move the oldest wait forward, release older answers and
    // any limit that only affected them. Keep the latest completion for
    // callers checking whether the provider has finished at all.
    pub(super) fn advance(&mut self, earlier: &dyn Fn(&str) -> bool) {
        let Some(index) = self
            .turns
            .iter()
            .rposition(|turn| turn.finished_at.as_deref().is_some_and(earlier))
        else {
            return;
        };
        self.preceding.clone_from(&self.turns[index].finished_at);
        self.limited = false;
        let drop = (index + 1).min(self.turns.len() - 1);
        for turn in self.turns.drain(..drop) {
            self.output -= turn.response.as_ref().map_or(0, String::len);
        }
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.turns.capacity() * size_of::<FinalTurn>()
            + self.turns.iter().map(FinalTurn::heap_bytes).sum::<usize>()
            + super::string_bytes(&self.preceding)
    }

    pub(super) fn push(&mut self, turn: FinalTurn) {
        let size = |turn: &FinalTurn| turn.response.as_ref().map_or(0, String::len);
        // Codex can finish the same turn twice, even across two reads.
        if let Some(last) = self.turns.back()
            && last.key == turn.key
        {
            self.output -= size(last);
            self.turns.pop_back();
        }
        self.output += size(&turn);
        self.turns.push_back(turn);
        while self.output > MAX_TRANSCRIPT_OUTPUT_BYTES || self.turns.len() > MAX_TRANSCRIPT_ENTRIES
        {
            self.limited = true;
            self.output -= size(&self.turns.pop_front().unwrap());
        }
    }
}

impl From<Finished> for ReplyHistory {
    fn from(history: Finished) -> Self {
        Self {
            turns: history.turns.into(),
            limited: history.limited,
            preceding: history.preceding,
        }
    }
}

pub(super) struct Window {
    pub(super) offset: u64,
    pub(super) records: Vec<u8>,
    pub(super) limited: bool,
    pub(super) preceding: Option<String>,
}

pub(super) fn window(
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
        #[cfg(test)]
        super::BYTES_READ.set(super::BYTES_READ.get() + records.len());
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
        #[cfg(test)]
        super::BYTES_READ.set(super::BYTES_READ.get() + bytes.len());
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

#[cfg(test)]
fn collect(
    provider: &str,
    initial: Option<u64>,
    mut offset: u64,
    records: &[u8],
) -> Result<ReplyHistory, String> {
    let (parse, _) = provider_parsers(provider)?;
    let mut collector = super::Collector::new(offset == 0, initial);
    let mut history = Finished::default();
    collector.read_records(records, &mut offset, provider, parse, Some(&mut history))?;
    Ok(history.into())
}

#[cfg(test)]
mod tests {
    use super::super::{BYTES_READ, SEAM_BYTES};
    use super::*;
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn waiting_again_reads_only_the_seam_and_the_append() {
        let root = tempfile::tempdir().unwrap();
        let roots = TranscriptRoots::in_state_directory(root.path());
        let project = roots.claude_projects.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let path = project.join("wait.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        writeln!(
            file,
            r#"{{"type":"user","uuid":"one","message":{{"content":"Ask"}}}}"#
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"system","data":"x".repeat(100_000)})
        )
        .unwrap();
        let read = || {
            read_since(&roots, "claude", "wait", None, None, |_| false)
                .unwrap()
                .turns
        };
        assert!(read().is_empty());
        let added = b"{\"type\":\"system\"}\n";
        file.write_all(added).unwrap();
        BYTES_READ.set(0);
        assert!(read().is_empty());
        assert_eq!(BYTES_READ.get(), SEAM_BYTES + added.len());
        let finish =
            |text| json!({"type":"assistant","message":{"content":text,"stop_reason":"end_turn"}});
        writeln!(file, "{}", finish("First")).unwrap();
        writeln!(
            file,
            r#"{{"type":"user","uuid":"two","message":{{"content":"Ask"}}}}"#
        )
        .unwrap();
        writeln!(file, "{}", finish("Second")).unwrap();
        for _ in 0..2 {
            let turns = read();
            assert_eq!(
                turns
                    .iter()
                    .map(|t| t.response.as_deref().unwrap())
                    .collect::<Vec<_>>(),
                ["First", "Second"]
            );
        }
        std::fs::write(
            &path,
            format!(
                "{}\n{}\n",
                json!({"type":"user","uuid":"new","message":{"content":"Ask"}}),
                finish("Replacement")
            ),
        )
        .unwrap();
        let turns = read();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].response.as_deref(), Some("Replacement"));
        // A rewrite with the same length must still invalidate the seam.
        let replacement = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, replacement.replace("Replacement", "Same length")).unwrap();
        assert_eq!(read()[0].response.as_deref(), Some("Same length"));
    }

    #[test]
    fn a_typed_message_keeps_only_its_number_among_the_inputs() {
        fn typed(text: &str) -> Option<u64> {
            text.strip_prefix("Typed message ")?.parse().ok()
        }
        let root = tempfile::tempdir().unwrap();
        let roots = TranscriptRoots::in_state_directory(root.path());
        let project = roots.claude_projects.join("project");
        for dir in [&project, &roots.codex_sessions, &roots.pi_sessions] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let claude = [
            json!({"type":"user","uuid":"one","timestamp":"01","message":{"role":"user",
                "content":[{"type":"text","text":"Typed message 7"}]}}),
            json!({"type":"attachment","attachment":{"type":"queued_command",
                "commandMode":"prompt","origin":{"kind":"human"},"prompt":"Typed message 8"}}),
            json!({"type":"user","uuid":"two","message":{"content":"Typed message seven"}}),
            json!({"type":"assistant","timestamp":"02",
                "message":{"content":"Done","stop_reason":"end_turn"}}),
        ];
        let codex = [
            json!({"type":"session_meta","payload":{"id":"typed"}}),
            json!({"type":"event_msg","timestamp":"01",
                "payload":{"type":"task_started","turn_id":"one"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user",
                "content":[{"type":"input_text","text":"Typed message 7"}]}}),
            json!({"type":"event_msg","payload":{"type":"user_message",
                "message":"Typed message 8"}}),
            json!({"type":"event_msg","payload":{"type":"user_message",
                "message":"Typed message seven"}}),
            json!({"type":"event_msg","timestamp":"02",
                "payload":{"type":"task_complete","last_agent_message":"Done"}}),
        ];
        let pi = [
            json!({"type":"session","version":3,"id":"typed","timestamp":"01","cwd":"/p"}),
            json!({"type":"message","id":"a","parentId":null,"timestamp":"01",
                "message":{"role":"user","content":"Typed message 7"}}),
            json!({"type":"message","id":"b","parentId":"a","timestamp":"01",
                "message":{"role":"user","content":"Typed message 8"}}),
            json!({"type":"message","id":"c","parentId":"b","timestamp":"01",
                "message":{"role":"user","content":"Typed message seven"}}),
            json!({"type":"message","id":"d","parentId":"c","timestamp":"02",
                "message":{"role":"assistant","stopReason":"stop",
                    "content":[{"type":"text","text":"Done"}]}}),
        ];
        let write = |path: std::path::PathBuf, rows: &[serde_json::Value]| {
            let rows: String = rows.iter().map(|row| format!("{row}\n")).collect();
            std::fs::write(path, rows).unwrap();
        };
        write(project.join("typed.jsonl"), &claude);
        write(roots.codex_sessions.join("rollout-typed.jsonl"), &codex);
        write(roots.pi_sessions.join("2026-12-27_typed.jsonl"), &pi);
        use super::super::InputOrigin::{Unattributed, WorkMessage};
        for provider in ["claude", "codex", "pi"] {
            let inputs = |typed: Option<TypedMessage>| {
                let history = read_since(&roots, provider, "typed", None, typed, |_| false);
                let turn = history.unwrap().turns.pop().unwrap();
                assert_eq!(turn.response.as_deref(), Some("Done"), "{provider}");
                turn.inputs
            };
            let known = [WorkMessage(7), WorkMessage(8), Unattributed];
            assert_eq!(inputs(Some(typed)), known, "{provider}");
            // A reader that knows no typed text never gets another's reading.
            assert_eq!(inputs(None), [const { Unattributed }; 3], "{provider}");
            assert_eq!(inputs(Some(typed)), known, "{provider}");
        }
    }

    #[test]
    fn a_full_discovery_pass_keeps_its_waiting_transcripts() {
        let root = tempfile::tempdir().unwrap();
        let roots = TranscriptRoots::in_state_directory(root.path());
        let project = roots.claude_projects.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let row = format!("{}\n", json!({"type":"system","data":"x".repeat(4096)}));
        for pass in 0..2 {
            BYTES_READ.set(0);
            for i in 0..200 {
                let id = format!("agent-{i}");
                if pass == 0 {
                    std::fs::write(project.join(format!("{id}.jsonl")), &row).unwrap();
                }
                assert!(
                    read_since(&roots, "claude", &id, None, None, |_| false)
                        .unwrap()
                        .turns
                        .is_empty()
                );
            }
        }
        assert_eq!(BYTES_READ.get(), 200 * SEAM_BYTES);
    }

    #[test]
    fn an_older_wait_searches_past_the_previous_boundary() {
        let root = tempfile::tempdir().unwrap();
        let roots = TranscriptRoots::in_state_directory(root.path());
        let project = roots.claude_projects.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let mut file = std::fs::File::create(project.join("wait.jsonl")).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"system","data":"x".repeat(100_000)})
        )
        .unwrap();
        for at in ["01", "03", "05"] {
            writeln!(
                file,
                "{}",
                json!({"type":"user","uuid":at,"message":{"content":"Ask"}})
            )
            .unwrap();
            writeln!(file, "{}", json!({"type":"assistant","timestamp":at,"message":{"content":at,"stop_reason":"end_turn"}})).unwrap();
        }
        let read = |since: &str| {
            read_since(&roots, "claude", "wait", None, None, |at| at < since).unwrap()
        };
        assert_eq!(read("04").turns.len(), 1);
        assert_eq!(read("02").turns.len(), 2);
        BYTES_READ.set(0);
        let later = read("04");
        assert_eq!(later.preceding.as_deref(), Some("03"));
        assert_eq!(later.turns.len(), 1);
        assert_eq!(BYTES_READ.get(), SEAM_BYTES);
    }

    #[test]
    fn an_unchanged_codex_archive_does_not_decode_again_to_reach_the_seam() {
        use ruzstd::encoding::{CompressionLevel, compress_to_vec};
        let root = tempfile::tempdir().unwrap();
        let roots = TranscriptRoots::in_state_directory(root.path());
        std::fs::create_dir_all(&roots.codex_sessions).unwrap();
        let path = roots.codex_sessions.join("rollout-archive.jsonl.zst");
        let records = br#"{"type":"session_meta","payload":{"id":"archive"}}
{"type":"event_msg","payload":{"type":"task_started","turn_id":"one"}}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"Done"}}
"#;
        std::fs::write(
            &path,
            compress_to_vec(&records[..], CompressionLevel::Fastest),
        )
        .unwrap();
        let read = || read_since(&roots, "codex", "archive", None, None, |_| false).unwrap();
        assert_eq!(read().turns.len(), 1);
        BYTES_READ.set(0);
        assert_eq!(read().turns[0].response.as_deref(), Some("Done"));
        assert_eq!(BYTES_READ.get(), 0);
        let changed = std::str::from_utf8(records)
            .unwrap()
            .replace("Done", "Replacement");
        std::fs::write(
            &path,
            compress_to_vec(changed.as_bytes(), CompressionLevel::Fastest),
        )
        .unwrap();
        assert_eq!(read().turns[0].response.as_deref(), Some("Replacement"));
    }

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
