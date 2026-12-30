//! What an Agent moved to another provider is told first (#2857). The new
//! provider has none of the conversation, so it is given what a fresh agent
//! loses: the person's words, what the last turn did and where it stopped,
//! and that what reached other people already happened. A Chat's are Dure's
//! own records; a terminal's are the transcript its provider wrote. The old
//! provider is never asked.

use dure_app::{
    AgentTimelineItemBodyV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
    AgentTimelineRowV1, AgentTimelineToolStateV1,
};
use dure_provider_profile::transcript::{
    ConversationTurnRole, ProviderConversationActivity, ProviderToolState, TOOL_SUMMARY_FIELDS,
    TranscriptEntryOrigin,
};
use serde_json::Value;

/// The person's newest messages it carries; the transcript holds the rest.
pub const MESSAGES: usize = 8;
/// The last turn's newest steps it lists.
const STEPS: usize = 30;
const MESSAGE_CHARS: usize = 4000;
const STEP_CHARS: usize = 160;
const RESULT_CHARS: usize = 600;
const LAST_WORDS_CHARS: usize = 1500;

/// A provider's transcript as a Chat records a conversation, with the marks
/// of its last turn: from the newest input, whoever sent it, to the
/// provider's final response when it gave one.
#[must_use]
pub fn transcript_bodies(activity: ProviderConversationActivity) -> Vec<AgentTimelineItemBodyV1> {
    let lifecycle = |state| AgentTimelineItemBodyV1::Lifecycle {
        state,
        detail: None,
    };
    let entries = activity.transcript.entries;
    if entries.is_empty() && activity.tools.is_empty() {
        return Vec::new();
    }
    // A summary the provider wrote is no input, nor is a command that asked
    // the agent for nothing. Where the read reaches no input at all, it is one
    // long turn.
    let turn = entries
        .iter()
        .rposition(|entry| {
            entry.role == ConversationTurnRole::User
                && !entry.asks_nothing
                && !matches!(
                    entry.origin,
                    Some(TranscriptEntryOrigin::ConversationSummary { .. })
                )
        })
        .unwrap_or_default();
    // Work a background task's end or a scheduled prompt starts has no input of
    // its own here, so an answer ends the turn only when nothing follows it.
    let finished = entries
        .iter()
        .rposition(|entry| entry.ends_turn)
        .is_some_and(|answer| {
            answer >= turn
                && entries[answer + 1..]
                    .iter()
                    .all(|entry| entry.origin.is_some() || entry.asks_nothing)
                && activity
                    .tools
                    .iter()
                    .all(|call| call.after_entries <= answer)
        });
    let mut tools = activity.tools.into_iter().peekable();
    let mut bodies = Vec::new();
    for index in 0..=entries.len() {
        while let Some(call) = tools.next_if(|call| call.after_entries <= index) {
            bodies.push(AgentTimelineItemBodyV1::Tool {
                tool_call_id: call.call_id,
                name: call.name,
                state: match call.state {
                    ProviderToolState::Running => AgentTimelineToolStateV1::Running,
                    ProviderToolState::Completed => AgentTimelineToolStateV1::Completed,
                    ProviderToolState::Failed => AgentTimelineToolStateV1::Failed,
                    ProviderToolState::Canceled => AgentTimelineToolStateV1::Canceled,
                },
                input: Some(call.input),
                output: None,
            });
        }
        if index == turn {
            bodies.push(lifecycle(AgentTimelineLifecycleStateV1::TurnStarted));
        }
        // What neither the person nor the agent said, such as Dure's own wake
        // or the provider's word that a limit stopped it, and commands to the
        // old program, such as `/usage`.
        let Some(entry) = entries
            .get(index)
            .filter(|entry| entry.origin.is_none() && !entry.reports_error && !entry.asks_nothing)
        else {
            continue;
        };
        bodies.push(AgentTimelineItemBodyV1::Message {
            role: match entry.role {
                ConversationTurnRole::User => AgentTimelineMessageRoleV1::User,
                ConversationTurnRole::Agent => AgentTimelineMessageRoleV1::Assistant,
            },
            markdown: entry.text.clone(),
        });
    }
    if finished {
        bodies.push(lifecycle(AgentTimelineLifecycleStateV1::TurnCompleted));
    }
    bodies
}

/// Where the new provider reads the whole conversation.
#[derive(Clone, Copy)]
pub enum Whole<'a> {
    /// The Chat goes on in the same timeline, which `dure transcript` reads
    /// under the Agent's name. Where it `rests`, no turn starts with the
    /// handover: it goes with the next message ([`with_message`]).
    Chat { agent: &'a str, rests: bool },
    /// `dure transcript` now reads the terminal's new conversation. The text
    /// has `room` bytes there. It is the first message, as a terminal has no
    /// queue to keep it in: where the Agent `rests`, it asks for no work.
    Terminal { room: usize, rests: bool },
}

/// The last line of a handover that asks for no work.
pub const WAITS: &str = "Don't start on it yet. Answer in one sentence that you have the work, \
                         then wait for the person.";

/// The text the new provider is told first: `rows` are the conversation's,
/// oldest first; `whole` says where the rest of it is, and `by_itself` that
/// Dure moved it at a limit rather than its person. Where it has too little
/// room, the oldest messages go first, then the earliest steps.
#[must_use]
pub fn text(
    source_provider: &str,
    target_provider: &str,
    whole: Whole<'_>,
    by_itself: bool,
    rows: Option<&[AgentTimelineItemBodyV1]>,
) -> String {
    let rows = rows.unwrap_or_default();
    let told = |messages, steps, chars| {
        let carried = Carried {
            messages,
            steps,
            chars,
        };
        text_with(
            source_provider,
            target_provider,
            whole,
            by_itself,
            rows,
            carried,
        )
    };
    let all = told(MESSAGES, STEPS, MESSAGE_CHARS);
    let Whole::Terminal { room, .. } = whole else {
        return all;
    };
    if all.len() <= room {
        return all;
    }
    (1..MESSAGES)
        .rev()
        .map(|messages| (messages, STEPS))
        .chain((0..STEPS).rev().map(|steps| (1, steps)))
        .map(|(messages, steps)| told(messages, steps, MESSAGE_CHARS))
        .find(|text| text.len() <= room)
        .unwrap_or_else(|| told(1, 0, MESSAGE_CHARS / 4))
}

/// Comes before the handover of an earlier move that no provider read.
pub const EARLIER: &str = "\n\nThe move before this one had a handover too, which nobody read. It follows \
    for what it says of the work, of what ended and of what may still run. It is older: where \
    you run and what to do next is what is said above.\n\n";

const ASKED_NOW: &str = "\n\n--- What you are asked now ---\n";

/// The most a handover and its message take as JSON: Claude's host refuses a
/// request over 256 KiB, whose other fields fit in the rest.
const REQUEST_BYTES: usize = 240 * 1024;

/// `message` as the new provider gets it: after the handovers no provider
/// read, `unread`, newest first. Where they don't fit with it, the older
/// ones are left out, then the end of the newest; the message is whole.
#[must_use]
pub fn with_message(unread: &[String], message: &str) -> String {
    let Some((newest, earlier)) = unread.split_first() else {
        return message.to_owned();
    };
    let mut room = REQUEST_BYTES.saturating_sub(json_bytes(message) + json_bytes(ASKED_NOW));
    let mut told = String::new();
    for one in newest.chars() {
        let bytes = json_char_bytes(one);
        if bytes > room {
            break;
        }
        room -= bytes;
        told.push(one);
    }
    if told.is_empty() {
        return message.to_owned();
    }
    for handover in earlier {
        let bytes = json_bytes(EARLIER) + json_bytes(handover);
        if bytes > room {
            break;
        }
        room -= bytes;
        told.push_str(EARLIER);
        told.push_str(handover);
    }
    format!("{told}{ASKED_NOW}{message}")
}

fn json_bytes(text: &str) -> usize {
    text.chars().map(json_char_bytes).sum()
}

/// The bytes `one` takes in a JSON string.
fn json_char_bytes(one: char) -> usize {
    match one {
        '"' | '\\' | '\n' | '\r' | '\t' => 2,
        one if one.is_control() => 6,
        one => one.len_utf8(),
    }
}

/// How much of the conversation the text carries.
struct Carried {
    messages: usize,
    steps: usize,
    /// Of each message.
    chars: usize,
}

fn text_with(
    source_provider: &str,
    target_provider: &str,
    whole: Whole<'_>,
    by_itself: bool,
    rows: &[AgentTimelineItemBodyV1],
    carried: Carried,
) -> String {
    let source = dure_app::provider_display_name(source_provider);
    let target = dure_app::provider_display_name(target_provider);
    let moved = if by_itself {
        format!("its {source} accounts reached their limits, so Dure moved it to {target}")
    } else {
        format!("the person moved it to {target}")
    };
    let mut parts = vec![format!(
        "You are this agent, going on with its work. Until now it ran on {source}; {moved}. To \
         the person you are the same agent: don't introduce yourself and don't start over."
    )];
    let messages: Vec<&str> = rows.iter().filter_map(person_message).collect();
    if !messages.is_empty() {
        let kept = &messages[messages.len().saturating_sub(carried.messages)..];
        let left_out = messages.len() - kept.len();
        let mut part = String::from("The person's messages, in their words, oldest first");
        if left_out > 0 {
            part.push_str(&match whole {
                Whole::Chat { .. } => {
                    format!(" (the {left_out} before them are in the transcript)")
                }
                Whole::Terminal { .. } => format!(" ({left_out} came before them)"),
            });
        }
        part.push_str(":\n");
        for (index, message) in kept.iter().enumerate() {
            part.push_str(&format!(
                "--- message {} ---\n{}\n",
                index + 1,
                cut(message, carried.chars, CutAt::End)
            ));
        }
        part.push_str("--- end of messages ---");
        parts.push(part);
    }
    let turn = last_turn(rows);
    if !turn.steps.is_empty() {
        let mut part = format!(
            "Its last turn ran {} step{}{}:",
            turn.steps.len(),
            if turn.steps.len() == 1 { "" } else { "s" },
            if turn.finished {
                ""
            } else {
                " and stopped before it finished"
            },
        );
        let shown = &turn.steps[turn.steps.len().saturating_sub(carried.steps)..];
        if shown.len() < turn.steps.len() {
            part.push_str(&format!(
                "\n- … {} earlier steps",
                turn.steps.len() - shown.len()
            ));
        }
        for step in shown {
            part.push_str(&format!("\n- [{}] {}", step.status, step.summary));
        }
        if let Some(result) = &turn.last_result {
            part.push_str(&format!(
                "\nThe end of its last step's result:\n```\n{result}\n```"
            ));
        }
        parts.push(part);
    }
    if let Some(words) = turn.last_words {
        parts.push(format!("Its last words to the person: \"{words}\""));
    }
    parts.push(
        "Steps above that reached other people or systems (messages, posts, pushes, \
         `dure send`) are done: never repeat them. A step without a result may or may not have \
         finished: if it reaches others, look whether it did before you do it again."
            .to_owned(),
    );
    parts.push(
        "Changes not committed in the checkout are the earlier turns' half-finished work: run \
         `git status` and read them before you build on them."
            .to_owned(),
    );
    parts.push(match whole {
        Whole::Chat { agent, .. } => format!(
            "The whole conversation, every step with its result: `dure transcript {agent} \
             --all`. Read it when you need more than this."
        ),
        Whole::Terminal { .. } => format!(
            "This is all you have of the conversation on {source}. If the work needs something \
             from it that is not here, ask the person."
        ),
    });
    parts.push(if matches!(whole, Whole::Chat { rests: true, .. }) {
        format!(
            "{} Do what you are asked at the end of this message; don't go on with earlier work \
             by yourself, and say nothing of this handover.",
            if turn.started && !turn.finished {
                "Your last turn was stopped when you moved."
            } else {
                "You were at rest when you moved."
            }
        )
    } else if turn.finished || !turn.started || matches!(whole, Whole::Terminal { rests: true, .. })
    {
        WAITS.to_owned()
    } else {
        "Go on from where the last turn stopped.".to_owned()
    });
    parts.join("\n\n")
}

/// What the person wrote, as a Chat records it.
#[must_use]
pub fn person_message(body: &AgentTimelineItemBodyV1) -> Option<&str> {
    match body {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown,
        } => Some(markdown),
        _ => None,
    }
}

struct Step {
    call: String,
    status: &'static str,
    summary: String,
}

#[derive(Default)]
struct LastTurn {
    started: bool,
    finished: bool,
    steps: Vec<Step>,
    last_result: Option<String>,
    last_words: Option<String>,
}

/// The newest turn in `rows`: what it ran, how its last step ended, and
/// whether it finished.
fn last_turn(rows: &[AgentTimelineItemBodyV1]) -> LastTurn {
    let start = rows
        .iter()
        .rposition(|row| {
            matches!(
                row,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnStarted,
                    ..
                }
            )
        })
        .or_else(|| rows.iter().rposition(|row| person_message(row).is_some()));
    let Some(start) = start else {
        return LastTurn::default();
    };
    let mut turn = LastTurn {
        started: true,
        ..LastTurn::default()
    };
    for row in &rows[start..] {
        match row {
            body @ AgentTimelineItemBodyV1::Tool {
                tool_call_id,
                input,
                output,
                ..
            } => {
                if let Some((status, summary)) = step_summary(body) {
                    let mut summary = cut(&summary, STEP_CHARS, CutAt::End);
                    // A call has a row for its start and one for its end, and
                    // either may be the one with its input. The step stands
                    // where its newest row does, so the last one is the step
                    // that `last_result` is of.
                    let started = turn
                        .steps
                        .iter()
                        .position(|step| step.call == *tool_call_id);
                    if let Some(started) = started.map(|index| turn.steps.remove(index))
                        && input.is_none()
                    {
                        summary = started.summary;
                    }
                    turn.steps.push(Step {
                        call: tool_call_id.clone(),
                        status,
                        summary,
                    });
                }
                turn.last_result = output
                    .as_ref()
                    .map(text_of)
                    .filter(|result| !result.trim().is_empty())
                    .map(|result| cut(result.trim_end(), RESULT_CHARS, CutAt::Start));
            }
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown,
            } => turn.last_words = Some(cut(markdown.trim(), LAST_WORDS_CHARS, CutAt::End)),
            AgentTimelineItemBodyV1::Lifecycle { state, .. } => match state {
                AgentTimelineLifecycleStateV1::TurnCompleted => turn.finished = true,
                AgentTimelineLifecycleStateV1::TurnFailed
                | AgentTimelineLifecycleStateV1::TurnCanceled => turn.finished = false,
                _ => {}
            },
            _ => {}
        }
    }
    turn
}

/// A step as a transcript names it, on one line: how it ended, and its tool
/// with what it ran (`Bash: cargo test`). `None` for a row that is no step.
fn step_summary(body: &AgentTimelineItemBodyV1) -> Option<(&'static str, String)> {
    let AgentTimelineItemBodyV1::Tool {
        name, state, input, ..
    } = body
    else {
        return None;
    };
    let status = match state {
        AgentTimelineToolStateV1::Completed => "done",
        AgentTimelineToolStateV1::Failed => "failed",
        AgentTimelineToolStateV1::Canceled => "canceled",
        AgentTimelineToolStateV1::Running => "no result",
    };
    Some((
        status,
        format!(
            "{name}: {}",
            input.as_ref().map_or_else(String::new, step_input)
        ),
    ))
}

/// The newest step of `newest_first` ([`step_summary`]), with its input from
/// whichever row of its call has it.
pub fn newest_step<'a>(
    mut newest_first: impl Iterator<Item = &'a AgentTimelineRowV1>,
) -> Option<(&'static str, String)> {
    let mut newest = newest_first.find_map(|row| {
        matches!(row.item.body, AgentTimelineItemBodyV1::Tool { .. }).then(|| row.item.body.clone())
    })?;
    if let AgentTimelineItemBodyV1::Tool {
        tool_call_id,
        input: missing @ None,
        ..
    } = &mut newest
    {
        *missing = newest_first.find_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Tool {
                tool_call_id: call,
                input,
                ..
            } if call == tool_call_id => input.clone(),
            _ => None,
        });
    }
    step_summary(&newest)
}

/// The part of a step's input that says what it did: the first field a
/// transcript reader names a tool row by (its file, command or query), or
/// else the input itself.
fn step_input(input: &Value) -> String {
    TOOL_SUMMARY_FIELDS
        .into_iter()
        .find_map(|key| match input.get(key) {
            Some(Value::String(text)) => Some(text.clone()),
            Some(Value::Array(parts)) => Some(
                parts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        })
        .unwrap_or_else(|| text_of(input))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A step's result as text: as it is when it is text, or the text it holds.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        // Claude records a command's `stdout`, or content blocks with `text`;
        // Codex a command's `aggregatedOutput`.
        Value::Object(fields) => ["stdout", "aggregatedOutput", "output", "content", "text"]
            .into_iter()
            .find_map(|key| fields.get(key).filter(|value| !value.is_null()))
            .map_or_else(|| value.to_string(), text_of),
        Value::Array(items) => items.iter().map(text_of).collect::<Vec<_>>().join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[derive(Clone, Copy)]
enum CutAt {
    /// Keeps the start.
    End,
    /// Keeps the end.
    Start,
}

/// `text` within `chars` characters, an ellipsis marking what was cut.
fn cut(text: &str, chars: usize, at: CutAt) -> String {
    let count = text.chars().count();
    if count <= chars {
        return text.to_owned();
    }
    match at {
        CutAt::End => format!("{}…", text.chars().take(chars).collect::<String>()),
        CutAt::Start => format!("…{}", text.chars().skip(count - chars).collect::<String>()),
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentTimelineCursorV1, AgentTimelineEpochV1, AgentTimelineItemDraftV1,
        AgentTimelineItemIdV1,
    };
    use dure_provider_profile::transcript;
    use serde_json::json;

    use super::*;

    fn rows(bodies: Vec<AgentTimelineItemBodyV1>) -> Vec<AgentTimelineRowV1> {
        bodies
            .into_iter()
            .enumerate()
            .map(|(index, body)| AgentTimelineRowV1 {
                cursor: AgentTimelineCursorV1 {
                    epoch: AgentTimelineEpochV1::new("epoch-1").unwrap(),
                    sequence: index as i64 + 1,
                },
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new(format!("claude-item-{index}")).unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body,
                    created_at_ms: 1,
                },
            })
            .collect()
    }

    fn bodies_of(rows: &[AgentTimelineRowV1]) -> Vec<AgentTimelineItemBodyV1> {
        rows.iter().map(|row| row.item.body.clone()).collect()
    }

    fn person(text: &str) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: text.into(),
        }
    }

    fn agent(text: &str) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            markdown: text.into(),
        }
    }

    fn lifecycle(state: AgentTimelineLifecycleStateV1) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Lifecycle {
            state,
            detail: None,
        }
    }

    fn tool(
        command: &str,
        state: AgentTimelineToolStateV1,
        output: Option<&str>,
    ) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Tool {
            tool_call_id: command.into(),
            name: "Bash".into(),
            state,
            input: Some(json!({ "command": command })),
            output: output.map(|output| json!(output)),
        }
    }

    #[test]
    fn a_stopped_turn_hands_over_the_persons_words_its_steps_and_what_reached_others() {
        let rows = rows(vec![
            person("Fix the refund bug, then tell the team with tools/notify."),
            lifecycle(AgentTimelineLifecycleStateV1::TurnStarted),
            tool(
                "python3 -m unittest",
                AgentTimelineToolStateV1::Completed,
                Some("OK"),
            ),
            tool(
                "./tools/notify \"Fixed refunds\"",
                AgentTimelineToolStateV1::Completed,
                Some("sent to #ledger-team"),
            ),
            agent("I'm notifying the team, then committing."),
            tool(
                "git commit -am fix",
                AgentTimelineToolStateV1::Running,
                None,
            ),
            lifecycle(AgentTimelineLifecycleStateV1::TurnFailed),
        ]);
        let told = text(
            "claude",
            "codex",
            Whole::Chat {
                agent: "fix-refunds",
                rests: false,
            },
            false,
            Some(&bodies_of(&rows)),
        );
        assert!(told.starts_with(
            "You are this agent, going on with its work. Until now it ran on Claude Code; the \
             person moved it to Codex."
        ));
        assert!(told.contains(
            "--- message 1 ---\nFix the refund bug, then tell the team with tools/notify.\n"
        ));
        assert!(told.contains("Its last turn ran 3 steps and stopped before it finished:"));
        assert!(told.contains("- [done] Bash: ./tools/notify \"Fixed refunds\""));
        assert!(told.contains("- [no result] Bash: git commit -am fix"));
        assert!(told.contains(
            "Its last words to the person: \"I'm notifying the team, then committing.\""
        ));
        assert!(told.contains("never repeat them"));
        assert!(told.contains("`dure transcript fix-refunds --all`"));
        assert!(told.ends_with("Go on from where the last turn stopped."));
    }

    #[test]
    fn a_call_is_one_step_with_the_input_of_whichever_row_has_it() {
        let without_input = |mut body: AgentTimelineItemBodyV1| {
            if let AgentTimelineItemBodyV1::Tool { input, .. } = &mut body {
                *input = None;
            }
            body
        };
        let started = tool("cargo test", AgentTimelineToolStateV1::Running, None);
        let ended = tool(
            "cargo test",
            AgentTimelineToolStateV1::Completed,
            Some("OK"),
        );
        for call in [
            [without_input(started.clone()), ended.clone()],
            [started.clone(), without_input(ended.clone())],
            [started, ended],
        ] {
            let mut bodies = vec![lifecycle(AgentTimelineLifecycleStateV1::TurnStarted)];
            bodies.extend(call);
            let rows = rows(bodies);
            let told = text(
                "claude",
                "codex",
                Whole::Chat {
                    agent: "agent-1",
                    rests: false,
                },
                false,
                Some(&bodies_of(&rows)),
            );
            assert!(told.contains(
                "ran 1 step and stopped before it finished:\n- [done] Bash: cargo test\n"
            ));
            assert_eq!(
                newest_step(rows.iter().rev()),
                Some(("done", "Bash: cargo test".to_owned()))
            );
        }
    }

    /// The result told is the last listed step's, also when calls overlap.
    #[test]
    fn a_call_that_ends_after_a_later_one_started_is_the_last_step() {
        let rows = rows(vec![
            lifecycle(AgentTimelineLifecycleStateV1::TurnStarted),
            tool("cargo test", AgentTimelineToolStateV1::Running, None),
            tool("git push", AgentTimelineToolStateV1::Running, None),
            tool(
                "cargo test",
                AgentTimelineToolStateV1::Completed,
                Some("OK"),
            ),
        ]);
        let told = text(
            "claude",
            "codex",
            Whole::Chat {
                agent: "agent-1",
                rests: false,
            },
            false,
            Some(&bodies_of(&rows)),
        );
        assert!(told.contains(
            "\n- [no result] Bash: git push\n- [done] Bash: cargo test\nThe end of its last step's \
             result:\n```\nOK\n```"
        ));
    }

    #[test]
    fn a_finished_turn_waits_for_the_person() {
        let rows = rows(vec![
            person("What does summary print?"),
            lifecycle(AgentTimelineLifecycleStateV1::TurnStarted),
            agent("The totals per category."),
            lifecycle(AgentTimelineLifecycleStateV1::TurnCompleted),
        ]);
        let told = text(
            "claude",
            "codex",
            Whole::Chat {
                agent: "agent-1",
                rests: false,
            },
            false,
            Some(&bodies_of(&rows)),
        );
        assert!(!told.contains("Its last turn ran"));
        assert!(
            told.ends_with(
                "Don't start on it yet. Answer in one sentence that you have the work, then wait for the person."
            )
        );
    }

    #[test]
    fn a_resting_move_waits_for_the_next_message_and_says_what_was_stopped() {
        let ending = |state| {
            let rows = rows(vec![
                person("Fix the refund bug."),
                lifecycle(AgentTimelineLifecycleStateV1::TurnStarted),
                lifecycle(state),
            ]);
            let whole = Whole::Chat {
                agent: "agent-1",
                rests: true,
            };
            text("claude", "codex", whole, false, Some(&bodies_of(&rows)))
        };
        let rested = ending(AgentTimelineLifecycleStateV1::TurnCompleted);
        assert!(rested.contains("You were at rest when you moved. Do what you are asked"));
        let stopped = ending(AgentTimelineLifecycleStateV1::TurnCanceled);
        assert!(stopped.contains("Your last turn was stopped when you moved. Do what you are"));
        for told in [rested, stopped] {
            assert!(!told.contains("Go on from where"));
            assert!(!told.contains("Answer in one sentence"));
        }
    }

    #[test]
    fn a_message_comes_after_every_handover_nobody_read_that_fits() {
        assert_eq!(with_message(&[], "Add the totals."), "Add the totals.");
        let asked = "\n\n--- What you are asked now ---\nAdd the totals.";
        let two = with_message(&["newer".into(), "older".into()], "Add the totals.");
        assert_eq!(two, format!("newer{EARLIER}older{asked}"));
        let long = "x".repeat(dure_app::MAX_AGENT_TIMELINE_TEXT_BYTES_V1);
        let one = with_message(&["newer".into(), long], "Add the totals.");
        assert_eq!(one, format!("newer{asked}"));
    }

    #[test]
    fn a_long_handover_leaves_room_for_the_message_as_a_request() {
        let bytes = |text: &str| serde_json::to_string(text).unwrap().len();
        let handover = "\"가\"\n".repeat(20 * 1024);
        assert!(bytes(&handover) < REQUEST_BYTES);
        let message = "x\n".repeat(50 * 1024);
        let given = with_message(&[handover.clone(), "older".into()], &message);
        assert!(given.starts_with(&handover[..1000]));
        assert!(given.ends_with(&format!("{ASKED_NOW}{message}")));
        assert!(!given.contains("older"));
        assert!(bytes(&given) <= REQUEST_BYTES + 2, "{}", bytes(&given));

        let whole = "x".repeat(REQUEST_BYTES);
        assert_eq!(with_message(&[handover], &whole), whole);
    }

    #[test]
    fn only_the_newest_messages_and_the_end_of_a_long_result_are_carried() {
        let mut bodies: Vec<_> = (1..=10).map(|n| person(&format!("message {n}"))).collect();
        bodies.push(lifecycle(AgentTimelineLifecycleStateV1::TurnStarted));
        let long = format!("{}END", "x".repeat(2000));
        bodies.push(tool(
            "cat big.log",
            AgentTimelineToolStateV1::Completed,
            Some(&long),
        ));
        let rows = rows(bodies);
        let told = text(
            "claude",
            "codex",
            Whole::Chat {
                agent: "agent-1",
                rests: false,
            },
            false,
            Some(&bodies_of(&rows)),
        );
        assert!(told.contains("oldest first (the 2 before them are in the transcript):"));
        assert!(!told.contains("message 2\n"));
        assert!(told.contains("--- message 8 ---\nmessage 10\n"));
        assert!(told.contains("END\n```"));
        assert!(!told.contains(&"x".repeat(RESULT_CHARS + 1)));
    }

    #[test]
    fn a_terminal_gets_the_newest_words_that_fit() {
        let long = |n: usize| format!("{n}번 {}", "가".repeat(MESSAGE_CHARS));
        let mut bodies: Vec<_> = (1..=8).map(|n| person(&long(n))).collect();
        bodies.push(lifecycle(AgentTimelineLifecycleStateV1::TurnStarted));
        for n in 0..STEPS {
            bodies.push(tool(
                &format!("{n} {}", "나".repeat(STEP_CHARS)),
                AgentTimelineToolStateV1::Completed,
                Some("OK"),
            ));
        }
        for room in [32 * 1024, 22 * 1024, 16 * 1024] {
            let told = text(
                "claude",
                "codex",
                Whole::Terminal { room, rests: false },
                false,
                Some(&bodies),
            );
            assert!(told.len() <= room, "{} of {room}", told.len());
            assert!(told.contains("8번 가"));
            assert!(!told.contains("1번 가"));
            assert!(told.contains("came before them):"));
            assert!(told.ends_with("Go on from where the last turn stopped."));
        }
    }

    #[test]
    fn unread_rows_still_point_to_the_transcript() {
        let told = text(
            "claude",
            "codex",
            Whole::Chat {
                agent: "agent-1",
                rests: false,
            },
            false,
            None,
        );
        assert!(told.contains("`dure transcript agent-1 --all`"));
        assert!(
            told.ends_with(
                "Don't start on it yet. Answer in one sentence that you have the work, then wait for the person."
            )
        );
    }

    /// A terminal's conversation is read from the file its provider wrote,
    /// with the turn a limit stopped told as stopped.
    #[test]
    fn a_terminals_transcript_hands_over_the_same() {
        let line = |value: Value| format!("{value}\n");
        let user = |text: &str| {
            line(json!({
                "type": "user", "message": { "role": "user", "content": text }
            }))
        };
        let assistant = |content: Value, stop: &str| {
            line(json!({
                "type": "assistant",
                "message": { "role": "assistant", "stop_reason": stop, "content": content }
            }))
        };
        let read = |text: String| {
            let home = tempfile::tempdir().unwrap();
            let folder = home.path().join("projects/-work");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("conversation-1.jsonl"), text).unwrap();
            transcript_bodies(
                transcript::read_roots_activity(
                    &transcript::TranscriptRoots::in_state_directory(home.path()),
                    "claude",
                    "conversation-1",
                )
                .unwrap(),
            )
        };
        let started = user("Fix the refund bug.")
            + &assistant(
                json!([{ "type": "tool_use", "id": "call-1", "name": "Bash",
                    "input": { "command": "cargo test" } }]),
                "tool_use",
            );
        let ending = |rests| {
            move |bodies: &[AgentTimelineItemBodyV1]| {
                let room = 32 * 1024;
                let whole = Whole::Terminal { room, rests };
                text("claude", "codex", whole, false, Some(bodies))
            }
        };
        let told = ending(false);
        let stopped = told(&read(started.clone()));
        assert!(stopped.contains("--- message 1 ---\nFix the refund bug.\n"));
        assert!(stopped.contains(
            "Its last turn ran 1 step and stopped before it finished:\n- [no result] Bash: cargo test"
        ));
        assert!(stopped.ends_with("Go on from where the last turn stopped."));
        // Its person interrupted that turn and moved the resting Agent.
        let rested = ending(true)(&read(started.clone()));
        assert!(rested.contains(" and stopped before it finished:"));
        assert!(rested.ends_with("then wait for the person."));
        assert!(!rested.contains("Go on from where"));
        // `dure transcript` reads the new conversation there.
        assert!(!stopped.contains("dure transcript"));
        // The limit's own message is not the agent's last word.
        let limit = line(json!({
            "type": "assistant", "isApiErrorMessage": true, "error": "rate_limit",
            "message": { "role": "assistant", "stop_reason": "stop_sequence", "content": [
                { "type": "text", "text": "You've hit your session limit · resets 4pm" }] }
        }));
        assert_eq!(told(&read(started.clone() + &limit)), stopped);
        // Nor is a command that asked the agent for nothing a new turn.
        let command = line(json!({
            "type": "user", "isMeta": true, "message": { "role": "user", "content":
                "<local-command-caveat>Not sent to you as a request.</local-command-caveat>" }
        })) + &user(
            "<command-name>/usage</command-name>\n<command-message>usage</command-message>\n\
             <command-args></command-args>",
        ) + &user("<local-command-stdout>Limit reached</local-command-stdout>");
        assert_eq!(told(&read(started.clone() + &limit + &command)), stopped);
        let answered =
            started + &assistant(json!([{ "type": "text", "text": "Fixed." }]), "end_turn");
        // A background task's end started more work, which the limit stopped.
        let went_on = told(&read(
            answered.clone()
                + &line(json!({
                    "type": "user", "origin": { "kind": "task-notification" },
                    "message": { "role": "user", "content": "The build finished." }
                }))
                + &assistant(
                    json!([{ "type": "tool_use", "id": "call-2", "name": "Bash",
                        "input": { "command": "git push" } }]),
                    "tool_use",
                )
                + &limit,
        ));
        assert!(went_on.contains(" and stopped before it finished:"));
        assert!(went_on.contains("Its last words to the person: \"Fixed.\""));
        assert!(went_on.ends_with("Go on from where the last turn stopped."));
        // So did a message that waited for the agent.
        let woken = told(&read(
            answered.clone() + &user(dure_provider_transcript::inbox_wake::InboxWake::RESUME),
        ));
        assert!(woken.ends_with("Go on from where the last turn stopped."));
        let finished = told(&read(answered.clone()));
        assert_eq!(told(&read(answered + &command)), finished);
        assert!(finished.contains("Its last words to the person: \"Fixed.\""));
        assert!(
            finished.ends_with(
                "Don't start on it yet. Answer in one sentence that you have the work, then wait for the person."
            )
        );
    }

    #[test]
    fn a_step_reads_as_either_provider_records_it() {
        assert_eq!(
            step_input(&json!({ "file_path": "src/export.rs", "old_string": "a;b" })),
            "src/export.rs"
        );
        assert_eq!(
            step_input(&json!({ "command": ["git", "push"], "cwd": "/w" })),
            "git push"
        );
        assert_eq!(
            text_of(&json!({ "stdout": "claude ran", "stderr": "", "interrupted": false })),
            "claude ran"
        );
        assert_eq!(
            text_of(&json!({ "exitCode": 0, "aggregatedOutput": "codex ran" })),
            "codex ran"
        );
        assert_eq!(
            text_of(&json!([{ "type": "text", "text": "a block" }])),
            "a block"
        );
    }
}
