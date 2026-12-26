//! The newest completed turn and the inputs it received, using the
//! provider's final markers. Hidden provider input still separates turns;
//! the visible transcript's last user entry is not a turn boundary.
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::SystemTime,
};

use serde_json::Value;

use crate::{
    ConversationTurnRole, InboxWake, Limits, MAX_TRANSCRIPT_SOURCE_BYTES, TranscriptRoots,
    TurnParser, conversation_path, follows_branch, provider_parsers, read_window,
};

/// How much of a transcript's end is read for its last finished turn, until
/// a read holds that turn whole. The last is all a read may take.
const WINDOWS: [u64; 3] = [1024 * 1024, 8 * 1024 * 1024, MAX_TRANSCRIPT_SOURCE_BYTES];
/// Conversations whose last read is kept, the latest asked about first.
const MAX_KEPT: usize = 32;
/// A longer answer is read again rather than kept in memory.
const MAX_KEPT_RESPONSE_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InputOrigin {
    InboxWake(InboxWake),
    /// The input carries Dure's send header; it is no proof of an author.
    AgentMessage,
    Provider,
    /// No marker says who supplied this text.
    Unattributed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FinalTurn {
    /// The provider's turn ID, or the native prompt record's own UUID.
    pub key: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub inputs: Vec<InputOrigin>,
    pub inputs_complete: bool,
    /// Exact first prompt, only when this read proves the conversation's first turn.
    pub initial_prompt: Option<String>,
    pub response: Option<String>,
}

/// The completed turn in the same bounded, branch-aware read used for the
/// transcript. The answer stays tied to that completed turn even when the
/// provider has already started another one.
pub fn read(
    roots: &TranscriptRoots,
    provider: &str,
    conversation: &str,
) -> Result<Option<FinalTurn>, String> {
    read_for_reply(roots, provider, conversation, None)
}

/// Prefer the first prompt's answer when the caller still needs it and
/// identified its record in the decoded prefix. Otherwise return the latest
/// completion with its own inputs, in the same bounded read.
pub fn read_for_reply(
    roots: &TranscriptRoots,
    provider: &str,
    conversation: &str,
    initial_prompt_at: Option<u64>,
) -> Result<Option<FinalTurn>, String> {
    let (parse, _) = provider_parsers(provider)?;
    let path = conversation_path(roots, provider, conversation)?;
    KEPT.read(&path, initial_prompt_at, || {
        // The first prompt and a branch are told only from the whole file.
        let whole = initial_prompt_at.is_some() || follows_branch(provider);
        let windows = if whole {
            &WINDOWS[WINDOWS.len() - 1..]
        } else {
            &WINDOWS[..]
        };
        let mut turn = None;
        for source in windows {
            let window = read_window(
                &path,
                provider,
                conversation,
                parse,
                None,
                Limits {
                    initial_prompt_at,
                    source: *source,
                    ..Limits::DEFAULT
                },
                None,
                0,
            )?;
            turn = window.final_turn;
            if window.final_turn_settled || window.from_start {
                break;
            }
        }
        Ok(turn)
    })
}

/// The last finished turns read in this process. Whoever waits for an answer
/// asks every few seconds, mostly about a file nothing was written to since.
static KEPT: Kept = Kept(Mutex::new(VecDeque::new()));

struct Kept(Mutex<VecDeque<KeptTurn>>);

struct KeptTurn {
    path: PathBuf,
    initial_prompt_at: Option<u64>,
    len: u64,
    modified: SystemTime,
    turn: Option<FinalTurn>,
}

impl Kept {
    fn read(
        &self,
        path: &Path,
        initial_prompt_at: Option<u64>,
        read: impl FnOnce() -> Result<Option<FinalTurn>, String>,
    ) -> Result<Option<FinalTurn>, String> {
        // Taken before the read: what is written during it is read next time.
        let stamp = fs::metadata(path)
            .and_then(|file| Ok((file.len(), file.modified()?)))
            .ok();
        let lock = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let earlier = {
            let mut kept = lock();
            kept.iter()
                .position(|it| it.path == path && it.initial_prompt_at == initial_prompt_at)
                .and_then(|index| kept.remove(index))
        };
        let turn = match earlier {
            Some(it) if Some((it.len, it.modified)) == stamp => it.turn,
            _ => read()?,
        };
        let small = turn
            .as_ref()
            .and_then(|turn| turn.response.as_ref())
            .is_none_or(|text| text.len() <= MAX_KEPT_RESPONSE_BYTES);
        if let Some((len, modified)) = stamp.filter(|_| small) {
            let mut kept = lock();
            kept.push_front(KeptTurn {
                path: path.to_owned(),
                initial_prompt_at,
                len,
                modified,
                turn: turn.clone(),
            });
            kept.truncate(MAX_KEPT);
        }
        Ok(turn)
    }
}

#[derive(Default)]
pub(crate) struct Collector {
    initial_prompt_at: Option<u64>,
    turn_key: Option<String>,
    inputs: Vec<InputOrigin>,
    started_at: Option<String>,
    completed: Option<FinalTurn>,
    last_finished: Option<FinalTurn>,
    inputs_complete: bool,
    after_completion: bool,
    first_turn: bool,
    initial_prompt: Option<String>,
    saw_input: bool,
    /// The turn being read began in these records, after an earlier one: any
    /// longer read tells the same of it.
    settled: bool,
    last_settled: bool,
}

impl Collector {
    pub(crate) fn has_initial_answer(&self) -> bool {
        !self.first_turn
            && self.last_finished.as_ref().is_some_and(|turn| {
                turn.initial_prompt.is_some()
                    && turn.inputs_complete
                    && turn.started_at.is_some()
                    && turn.response.is_some()
            })
    }

    pub(crate) fn new(from_start: bool, initial_prompt_at: Option<u64>) -> Self {
        Self {
            initial_prompt_at,
            inputs_complete: from_start,
            first_turn: from_start,
            ..Self::default()
        }
    }

    pub(crate) fn unread_record(&mut self) {
        self.inputs_complete = false;
        self.after_completion = false;
        self.completed = None;
        self.turn_key = None;
        self.inputs.clear();
        self.started_at = None;
        self.first_turn = false;
        self.initial_prompt = None;
    }

    pub(crate) fn record(&mut self, provider: &str, value: &Value, offset: u64, parse: TurnParser) {
        let parsed = parse(value);
        let payload = value.get("payload").unwrap_or(value);
        let started = payload.get("type").and_then(Value::as_str) == Some("task_started");
        // Preserve Codex's task ID and start time before the prompt, but
        // don't take a local command's UUID for the turn's identity.
        if !started && self.initial_prompt_at.is_some_and(|at| offset < at) {
            return;
        }
        let input = match parsed.as_ref() {
            Some((ConversationTurnRole::User, text)) => Some(input_origin(text)),
            // Even input the visible transcript leaves out separates turns.
            _ if (value.get("type").and_then(Value::as_str) == Some("user")
                && value
                    .pointer("/message/content")
                    .and_then(crate::text_content)
                    .is_some())
                || value.pointer("/attachment/type").and_then(Value::as_str)
                    == Some("queued_command")
                || crate::codex_user_text(value).is_some()
                || (provider == "antigravity"
                    && crate::antigravity::antigravity_hidden_input(value)) =>
            {
                Some(InputOrigin::Provider)
            }
            _ => None,
        };
        // A Claude command or retry can add user records within one turn.
        if started || (input.is_some() && self.after_completion) {
            if self.turn_key.is_some() || self.after_completion || self.saw_input {
                self.first_turn = false;
                self.initial_prompt = None;
                self.settled = true;
            }
            self.inputs.clear();
            self.started_at = timestamp(value);
            self.turn_key = None;
            self.completed = None;
            self.inputs_complete = true;
            self.after_completion = false;
        }
        if self.turn_key.is_none() {
            self.turn_key = payload
                .get("turn_id")
                .or_else(|| value.get("prompt_id"))
                .or_else(|| {
                    (input.is_some() && value.get("type").and_then(Value::as_str) == Some("user"))
                        .then(|| value.get("uuid"))
                        .flatten()
                })
                .or_else(|| {
                    (provider == "pi" && input.is_some())
                        .then(|| value.get("id"))
                        .flatten()
                })
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    (provider == "antigravity" && input.is_some())
                        .then(|| value.get("step_index").and_then(Value::as_u64))
                        .flatten()
                        .map(|index| format!("step-{index}"))
                });
        }
        if let Some(input) = input {
            if self.first_turn
                && !self.saw_input
                && self.initial_prompt_at.is_none_or(|at| at == offset)
                && let Some((ConversationTurnRole::User, text)) = parsed.as_ref()
                && text.len() <= 16 * 1024
            {
                self.initial_prompt = Some(text.clone());
            }
            self.saw_input = true;
            if self.started_at.is_none() {
                self.started_at = timestamp(value);
            }
            // Bound metadata as well as the transcript itself. Missing
            // context stays unattributed rather than granting provenance.
            if self.inputs.len() < 255 {
                self.inputs.push(input);
            } else if self.inputs.len() == 255 {
                self.inputs.push(InputOrigin::Provider);
                self.inputs_complete = false;
            }
        }
        if ended(provider, value) {
            self.after_completion = true;
            self.last_settled = self.settled;
            // A provider can record both a final message and its turn's
            // completion. They describe one turn with the same inputs.
            let Some(key) = self.turn_key.clone() else {
                self.last_finished = None;
                return;
            };
            self.completed = Some(FinalTurn {
                key,
                started_at: self.started_at.clone(),
                finished_at: timestamp(value),
                inputs: self.inputs.clone(),
                inputs_complete: self.inputs_complete,
                initial_prompt: self.initial_prompt.clone(),
                response: provider_final_response(provider, value)
                    .filter(|text| !text.trim().is_empty())
                    .or_else(|| {
                        self.completed
                            .as_ref()
                            .and_then(|turn| turn.response.clone())
                    }),
            });
            self.last_finished = self.completed.clone();
        }
    }

    /// The last finished turn, and whether a longer read would tell the same.
    pub(crate) fn finish(self) -> (Option<FinalTurn>, bool) {
        (self.last_finished, self.last_settled)
    }
}

#[must_use]
pub fn input_origin(text: &str) -> InputOrigin {
    if let Some(wake) = InboxWake::read(text) {
        InputOrigin::InboxWake(wake)
    } else if text.starts_with("[dure send · ") {
        InputOrigin::AgentMessage
    } else {
        InputOrigin::Unattributed
    }
}

fn timestamp(value: &Value) -> Option<String> {
    value
        .get("timestamp")
        .or_else(|| value.get("created_at"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Whether a Claude record is the answer that ended its turn.
#[must_use]
pub fn claude_turn_ended(value: &Value) -> bool {
    value
        .pointer("/message/stop_reason")
        .and_then(Value::as_str)
        == Some("end_turn")
}

fn ended(provider: &str, value: &Value) -> bool {
    match provider {
        "claude" => claude_turn_ended(value),
        "codex" => {
            let payload = value.get("payload").unwrap_or(value);
            payload.get("type").and_then(Value::as_str) == Some("task_complete")
                || payload.get("phase").and_then(Value::as_str) == Some("final_answer")
        }
        "pi" => crate::pi::pi_final_reply(value),
        "antigravity" => crate::antigravity::antigravity_final_reply(value),
        _ => false,
    }
}

/// Preserve explicit final markers; a tool preamble is not a final response.
pub fn provider_final_response(provider: &str, value: &Value) -> Option<String> {
    match provider {
        "claude" if claude_turn_ended(value) => crate::claude_turn(value)
            .filter(|(role, _)| *role == ConversationTurnRole::Agent)
            .map(|(_, text)| text),
        "codex" => {
            let payload = value.get("payload").unwrap_or(value);
            if payload.get("type").and_then(Value::as_str) == Some("task_complete") {
                return payload
                    .get("last_agent_message")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            (payload.get("phase").and_then(Value::as_str) == Some("final_answer"))
                .then(|| crate::codex_turn(value))
                .flatten()
                .filter(|(role, _)| *role == ConversationTurnRole::Agent)
                .map(|(_, text)| text)
        }
        "pi" if crate::pi::pi_final_reply(value) => crate::pi_turn(value)
            .filter(|(role, _)| *role == ConversationTurnRole::Agent)
            .map(|(_, text)| text),
        "antigravity" if crate::antigravity::antigravity_final_reply(value) => {
            crate::antigravity_turn(value)
                .filter(|(role, _)| *role == ConversationTurnRole::Agent)
                .map(|(_, text)| text)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn collect(records: Vec<Value>) -> Option<FinalTurn> {
        let mut collector = Collector::new(true, None);
        for (index, value) in records.iter().enumerate() {
            collector.record("claude", value, index as u64, crate::claude_turn);
        }
        collector.finish().0
    }

    fn input(text: &str) -> Value {
        json!({"type":"user", "uuid":format!("prompt-{text}"), "timestamp":"2026-12-21T01:00:00Z", "message":{"content":text}})
    }

    fn done(id: &str, text: &str) -> Value {
        json!({"type":"assistant", "uuid":id, "timestamp":"2026-12-21T01:00:05Z", "message":{"content":text,"stop_reason":"end_turn"}})
    }

    fn claude_reply(between: &str, next: &str, answer: &str) -> FinalTurn {
        let root = tempfile::tempdir().unwrap();
        let roots = TranscriptRoots::in_state_directory(root.path());
        let project = roots.claude_projects.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let history = format!(
            "{}\n{between}\n{}\n{}\n",
            input("First"),
            input(next),
            done("two", answer)
        );
        std::fs::write(project.join("test.jsonl"), history).unwrap();
        let held = read_for_reply(&roots, "claude", "test", Some(0))
            .unwrap()
            .unwrap();
        assert_eq!(held, read(&roots, "claude", "test").unwrap().unwrap());
        held
    }

    #[test]
    fn a_retry_before_claudes_first_end_has_the_same_inputs_for_both_reads() {
        let error = json!({"type":"assistant", "isApiErrorMessage":true,
                "message":{"content":"API error", "stop_reason":null}})
        .to_string();
        // Neither a blank line nor an API error marks a turn boundary.
        for (between, next) in [("", "Second"), (error.as_str(), "continue")] {
            let turn = claude_reply(between, next, "First answer");
            assert_eq!(turn.key, "prompt-First");
            assert_eq!(turn.initial_prompt.as_deref(), Some("First"));
            assert_eq!(turn.response.as_deref(), Some("First answer"));
        }
    }

    #[test]
    fn a_missing_or_empty_first_answer_leaves_the_next_turn_its_own_inputs() {
        // An unreadable record breaks the chain of inputs.
        for end in ["{".to_string(), done("one", "").to_string()] {
            let turn = claude_reply(&end, "Second", "Second answer");
            assert_eq!(turn.key, "prompt-Second");
            assert_eq!(turn.initial_prompt, None);
            assert_eq!(turn.response.as_deref(), Some("Second answer"));
        }
    }

    #[test]
    fn only_the_first_turn_carries_the_initial_prompt() {
        let first = collect(vec![input("A first note"), done("first", "The answer")]).unwrap();
        assert_eq!(first.initial_prompt.as_deref(), Some("A first note"));
        let repeated = collect(vec![
            input("A first note"),
            done("first", "The answer"),
            input("A first note"),
            done("later", "Another answer"),
        ])
        .unwrap();
        assert_eq!(repeated.initial_prompt, None);
    }

    #[test]
    fn a_partial_window_needs_a_turn_boundary_before_its_inputs_are_complete() {
        let mut collector = Collector::new(false, None);
        collector.record(
            "claude",
            &input("steered into an earlier turn"),
            90,
            crate::claude_turn,
        );
        collector.record(
            "claude",
            &done("partial", "Partial context"),
            100,
            crate::claude_turn,
        );
        assert!(!collector.last_finished.as_ref().unwrap().inputs_complete);
        collector.record("claude", &input("a new turn"), 110, crate::claude_turn);
        collector.record(
            "claude",
            &done("complete", "Complete context"),
            120,
            crate::claude_turn,
        );
        assert!(collector.finish().0.unwrap().inputs_complete);
    }

    #[test]
    fn a_background_turn_never_inherits_the_previous_persons_input() {
        let wake = InboxWake::for_message("abcdef012345");
        let mut background = input("A scheduled task woke up");
        background["isMeta"] = json!(true);
        let turn = collect(vec![
            input(&wake),
            done("person-answer", "The answer"),
            background,
            done("background", "Task done"),
        ])
        .unwrap();
        assert_eq!(turn.key, "prompt-A scheduled task woke up");
        assert_eq!(turn.inputs, [InputOrigin::Provider]);
    }

    #[test]
    fn a_steered_wake_belongs_to_the_turn_that_read_it() {
        let wake = InboxWake::for_message("abcdef012345");
        let steer = json!({"type":"attachment", "attachment": {
            "type":"queued_command", "commandMode":"prompt", "origin":{"kind":"human"}, "prompt":wake,
        }});
        let turn = collect(vec![
            input("Keep working"),
            steer,
            done("steered", "Here is the answer"),
        ])
        .unwrap();
        assert_eq!(turn.inputs.len(), 2);
        assert!(
            matches!(&turn.inputs[1], InputOrigin::InboxWake(wake) if wake.reference == "abcdef012345")
        );
    }

    #[test]
    fn a_turn_without_words_never_reuses_the_previous_answer() {
        let turn = collect(vec![
            input("First"),
            done("one", "Old answer"),
            input("Next"),
            done("two", ""),
        ])
        .unwrap();
        assert_eq!(turn.key, "prompt-Next");
        assert_eq!(turn.response, None);
    }

    #[test]
    fn a_finished_turn_keeps_its_own_inputs_after_the_next_turn_starts() {
        let turn = collect(vec![
            input("First"),
            done("one", "Old answer"),
            input("Next"),
        ])
        .unwrap();
        assert_eq!(turn.key, "prompt-First");
        assert_eq!(turn.response.as_deref(), Some("Old answer"));
    }

    /// The last turn as one read of the whole file tells it.
    fn whole_read(path: &Path) -> Option<FinalTurn> {
        read_window(
            path,
            "claude",
            "test",
            crate::claude_turn,
            None,
            Limits::DEFAULT,
            None,
            0,
        )
        .unwrap()
        .final_turn
    }

    #[test]
    fn a_read_of_the_end_tells_what_the_whole_transcript_does() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.jsonl");
        let work =
            |bytes: usize| json!({"type":"assistant", "message":{"content":"x".repeat(bytes)}});
        let mib = 1024 * 1024;
        // How much the first and the last turn write before they end, and
        // whether another turn began since.
        for (first, last, open) in [
            (3 * mib, 10, false),
            (10, 3 * mib, false),
            (3 * mib, 3 * mib, true),
            (10, 9 * mib, true),
            (9 * mib, 10, true),
        ] {
            let mut records = vec![
                input("One"),
                work(first),
                done("one", "First answer"),
                input("Two"),
                input("Steered"),
                work(last),
                done("two", "Second answer"),
            ];
            if open {
                records.extend([input("Three"), work(2 * mib)]);
            }
            let text: String = records.iter().map(|record| format!("{record}\n")).collect();
            fs::write(&path, text).unwrap();
            let mut turn = None;
            for source in WINDOWS {
                let window = read_window(
                    &path,
                    "claude",
                    "test",
                    crate::claude_turn,
                    None,
                    Limits {
                        source,
                        ..Limits::DEFAULT
                    },
                    None,
                    0,
                )
                .unwrap();
                turn = window.final_turn;
                if window.final_turn_settled {
                    // The first window that settles it says all of it.
                    break;
                }
            }
            let whole = whole_read(&path);
            assert_eq!(whole.as_ref().unwrap().inputs.len(), 2);
            assert_eq!(turn, whole, "{first} {last} {open}");
        }
    }

    #[test]
    fn a_conversations_only_turn_keeps_its_first_prompt_however_long_it_is() {
        let root = tempfile::tempdir().unwrap();
        let roots = TranscriptRoots::in_state_directory(root.path());
        let project = roots.claude_projects.join("project");
        fs::create_dir_all(&project).unwrap();
        let path = project.join("only.jsonl");
        let work = json!({"type":"assistant", "message":{"content":"x".repeat(3 * 1024 * 1024)}});
        fs::write(
            &path,
            format!("{}\n{work}\n{}\n", input("One"), done("one", "Answer")),
        )
        .unwrap();
        let turn = read(&roots, "claude", "only").unwrap().unwrap();
        assert_eq!(turn.initial_prompt.as_deref(), Some("One"));
        assert_eq!(turn.key, "prompt-One");
    }

    #[test]
    fn a_transcript_is_read_again_only_once_something_was_written_to_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.jsonl");
        let kept = Kept(Mutex::new(VecDeque::new()));
        let reads = std::cell::Cell::new(0);
        let look = |at: Option<u64>| {
            kept.read(&path, at, || {
                reads.set(reads.get() + 1);
                Ok(whole_read(&path))
            })
        };
        fs::write(&path, format!("{}\n", input("One"))).unwrap();
        // That there is no answer yet is kept too.
        assert_eq!((look(None).unwrap(), look(None).unwrap()), (None, None));
        assert_eq!(reads.get(), 1);
        let answered = format!("{}\n{}\n", input("One"), done("one", "Answer"));
        fs::write(&path, &answered).unwrap();
        let turn = look(None).unwrap();
        assert_eq!(turn.as_ref().unwrap().response.as_deref(), Some("Answer"));
        assert_eq!(look(None).unwrap(), turn);
        assert_eq!(reads.get(), 2);
        // A look for the first prompt's answer is one of its own.
        look(Some(0)).unwrap();
        assert_eq!((look(None).unwrap(), reads.get()), (turn, 3));
        // What can't be read is asked about again.
        fs::remove_file(&path).unwrap();
        assert!(kept.read(&path, None, || Err("gone".to_owned())).is_err());
        assert!(kept.read(&path, None, || Err("gone".to_owned())).is_err());
    }

    #[test]
    fn only_so_many_answers_and_no_long_one_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let kept = Kept(Mutex::new(VecDeque::new()));
        for index in 0..=MAX_KEPT {
            let path = root.path().join(index.to_string());
            fs::write(&path, "").unwrap();
            kept.read(&path, None, || Ok(None)).unwrap();
        }
        assert_eq!(kept.0.lock().unwrap().len(), MAX_KEPT);
        let long = root.path().join("long");
        let answer = "x".repeat(MAX_KEPT_RESPONSE_BYTES + 1);
        fs::write(
            &long,
            format!("{}\n{}\n", input("One"), done("one", &answer)),
        )
        .unwrap();
        assert!(
            kept.read(&long, None, || Ok(whole_read(&long)))
                .unwrap()
                .is_some()
        );
        assert!(kept.0.lock().unwrap().iter().all(|it| it.path != long));
    }
}
