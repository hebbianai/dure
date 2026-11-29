use hmux_client::TerminalSurfaceAttachment;
use serde_json::{Value, json};
use std::str::FromStr;
use std::time::{Duration, Instant};
use terminal_state_protocol::{KeyInputIntent, input_receipt};

pub(super) const CAPABILITY: &str = "semantic_key_input_v1";
/// `command-input --key … --draft-guard-wait-ms` writes the batch as one
/// draft-guarded Host transaction where the target Host negotiates it.
pub(super) const DRAFT_GUARDED_CAPABILITY: &str = "draft_guarded_key_input_v1";
pub(super) const MAX_KEYS: usize = terminal_state_protocol::MAX_DRAFT_GUARDED_KEYS;
/// The whole batch's budget for Host receipts, after any draft wait.
const BATCH_TIMEOUT: Duration = Duration::from_secs(10);

/// CLI spelling only. The Host remains the terminal-mode/byte-encoding authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NamedKey {
    key: String,
    code: String,
    modifiers: u32,
}

impl FromStr for NamedKey {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.len() > 128 {
            return Err("key name exceeds 128 bytes".into());
        }
        let mut name = value;
        let mut modifiers = 0;
        // KeyInputIntent's protocol bit layout: shift=1, alt=2, control=4.
        loop {
            let prefix = [
                ("Ctrl+", 4),
                ("C-", 4),
                ("Alt+", 2),
                ("M-", 2),
                ("Shift+", 1),
                ("S-", 1),
            ]
            .into_iter()
            .find(|(prefix, _)| name.starts_with(prefix));
            let Some((prefix, bit)) = prefix else { break };
            if modifiers & bit != 0 {
                return Err("duplicate key modifier".into());
            }
            modifiers |= bit;
            name = &name[prefix.len()..];
        }
        let code = match name {
            "Enter" | "Tab" | "Backspace" | "Home" | "End" | "PageUp" | "PageDown" | "Insert"
            | "Delete" => name.to_string(),
            "Esc" | "Escape" => "Escape".into(),
            "Up" | "ArrowUp" => "ArrowUp".into(),
            "Down" | "ArrowDown" => "ArrowDown".into(),
            "Left" | "ArrowLeft" => "ArrowLeft".into(),
            "Right" | "ArrowRight" => "ArrowRight".into(),
            "Space" => "Space".into(),
            "F1" | "F2" | "F3" | "F4" | "F5" | "F6" | "F7" | "F8" | "F9" | "F10" | "F11"
            | "F12" => name.to_string(),
            _ if name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic() => {
                format!("Key{}", name.to_ascii_uppercase())
            }
            _ if name.len() == 1 && name.as_bytes()[0].is_ascii_digit() => format!("Digit{name}"),
            _ => {
                return Err(format!(
                    "unsupported key {value:?}; use --text for literal input"
                ));
            }
        };
        let key = if code == "Space" {
            " ".into()
        } else if name.len() == 1 {
            if modifiers & 1 != 0 {
                name.to_ascii_uppercase()
            } else {
                name.into()
            }
        } else {
            code.clone()
        };
        Ok(Self {
            key,
            code,
            modifiers,
        })
    }
}

impl From<NamedKey> for KeyInputIntent {
    fn from(key: NamedKey) -> Self {
        Self {
            key: key.key,
            code: key.code,
            modifiers: key.modifiers,
            repeat: false,
        }
    }
}

/// Writes one ordered key batch and reports each key's record. Without
/// `draft_guard` every key is its own write, as a person types them. With it,
/// on a Host that can guard them, the keys between Escapes are each written as
/// one draft-guarded transaction, which every key in it reports: it waits up
/// to that long (shared by the batch) while the terminal is the person's,
/// then refuses with nothing written. Each Escape is written on its own, as
/// typed, see [`guarded_writes`]. A batch that is one write is `atomic`. A
/// Host that cannot guard the batch gets every key as typed, and the report
/// says `draftGuarded: false`.
pub(super) fn send_batch(
    surface: &mut TerminalSurfaceAttachment,
    keys: Vec<NamedKey>,
    draft_guard: Option<Duration>,
) -> Value {
    let terminal_epoch = surface.current_frame().terminal_epoch().to_string();
    let started = Instant::now();
    let guarded = draft_guard
        .map(|wait| (wait, guarded_writes(&keys)))
        .filter(|(_, writes)| {
            writes.iter().all(|write| match write {
                Write::Typed(_) => true,
                Write::Guarded(keys) => surface.supports_draft_guarded_keys(keys),
            })
        });
    let (wait, writes) = match guarded {
        Some((wait, writes)) => (Some(wait), writes),
        None => (None, keys.into_iter().map(Write::Typed).collect()),
    };
    let wait_deadline = started + wait.unwrap_or_default();
    let deadline = wait_deadline + BATCH_TIMEOUT;
    let atomic = writes.len() == 1;
    let mut receipts = Vec::new();
    let mut error = None;
    for write in writes {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let (count, sent) = match write {
            _ if remaining.is_zero() => (
                0,
                Err(KeyFailure::new(
                    "hmux_terminal_input_deadline_exhausted",
                    "Key batch deadline elapsed before this key was sent",
                    "not_written",
                )),
            ),
            Write::Typed(key) => (1, send_typed(surface, key, remaining)),
            Write::Guarded(keys) => (
                keys.len(),
                surface
                    .send_draft_guarded_keys_confirmed(
                        keys,
                        wait_deadline.saturating_duration_since(Instant::now()),
                        remaining,
                    )
                    .map_err(|error| {
                        let state = if error.delivery_state() == "not_written" {
                            "not_written"
                        } else {
                            "outcome_unknown"
                        };
                        KeyFailure::new(error.code(), error.to_string(), state)
                    }),
            ),
        };
        match sent {
            Ok(receipt) => receipts.extend(std::iter::repeat_n(written_record(&receipt), count)),
            Err(failure) => {
                let delivery_state = if failure.state == "not_written" && !receipts.is_empty() {
                    "partial"
                } else {
                    failure.state
                };
                error = Some(json!({"code": failure.code, "message": failure.message,
                    "keyIndex": receipts.len(), "keyDeliveryState": failure.state,
                    "deliveryState": delivery_state}));
                break;
            }
        }
    }
    let mut report = json!({"schemaVersion": 1, "ok": error.is_none(),
        "receipt": {"terminalEpoch": terminal_epoch, "keys": receipts}});
    if wait.is_some() && atomic && error.is_none() {
        report["receipt"]["atomic"] = true.into();
    }
    if draft_guard.is_some() {
        report["receipt"]["draftGuarded"] = wait.is_some().into();
    }
    if let Some(error) = error {
        report["error"] = error;
    }
    report
}

/// One write of a key batch.
enum Write {
    /// One key, as a person types it.
    Typed(NamedKey),
    /// Keys written as one draft-guarded Host transaction.
    Guarded(Vec<KeyInputIntent>),
}

/// A guarded batch's writes: each run of keys between Escapes is one guarded
/// write, and each Escape is a write of its own, as typed. Escape is never
/// guarded, and in a terminal's legacy key encoding it is a lone ESC byte
/// that a program reading it with the next key's bytes takes as Alt plus that
/// key: in one write, Escape then Enter would be Alt+Enter, a newline instead
/// of a submit. The guarded write that follows it waits out the Host's settle
/// first, so the program reads the Escape alone.
fn guarded_writes(keys: &[NamedKey]) -> Vec<Write> {
    let mut writes = Vec::new();
    let mut run = Vec::new();
    for key in keys {
        if key.code == "Escape" {
            if !run.is_empty() {
                writes.push(Write::Guarded(std::mem::take(&mut run)));
            }
            writes.push(Write::Typed(key.clone()));
        } else {
            run.push(KeyInputIntent::from(key.clone()));
        }
    }
    if !run.is_empty() {
        writes.push(Write::Guarded(run));
    }
    writes
}

fn written_record(receipt: &terminal_state_protocol::InputReceipt) -> Value {
    json!({"recordId": receipt.in_reply_to_record_id.to_string(), "state": "written_to_pty"})
}

/// Why one write of a batch did not complete, and whether it reached the PTY.
struct KeyFailure {
    code: String,
    message: String,
    state: &'static str,
}

impl KeyFailure {
    fn new(code: impl Into<String>, message: impl Into<String>, state: &'static str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            state,
        }
    }
}

/// One key as one Host record, as a person types it.
fn send_typed(
    surface: &mut TerminalSurfaceAttachment,
    key: NamedKey,
    remaining: Duration,
) -> Result<terminal_state_protocol::InputReceipt, KeyFailure> {
    match surface.send_key_confirmed(key.key, key.code, key.modifiers, false, remaining) {
        Ok(receipt) => match &receipt.outcome {
            Some(input_receipt::Outcome::WrittenToPty(_)) => Ok(receipt),
            Some(input_receipt::Outcome::Refused(reason)) => Err(KeyFailure::new(
                "hmux_terminal_input_refused",
                format!("Host refused key input ({})", reason.reason),
                "not_written",
            )),
            Some(input_receipt::Outcome::Failed(reason)) => Err(KeyFailure::new(
                "hmux_terminal_input_failed",
                format!("Host failed key input ({})", reason.reason),
                "outcome_unknown",
            )),
            None => Err(KeyFailure::new(
                "hmux_terminal_input_receipt_invalid",
                "Host returned no final key outcome",
                "outcome_unknown",
            )),
        },
        Err(error) => Err(KeyFailure::new(
            error.code(),
            error.to_string(),
            "outcome_unknown",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_names_and_modifier_combinations_without_encoding_bytes() {
        for (name, key, code, modifiers) in [
            ("C-c", "c", "KeyC", 4),
            ("Ctrl+c", "c", "KeyC", 4),
            ("Ctrl+Shift+c", "C", "KeyC", 5),
            ("M-S-Left", "ArrowLeft", "ArrowLeft", 3),
            ("Up", "ArrowUp", "ArrowUp", 0),
            ("Esc", "Escape", "Escape", 0),
            ("Enter", "Enter", "Enter", 0),
            ("Shift+Tab", "Tab", "Tab", 1),
            ("C-Space", " ", "Space", 4),
            ("F12", "F12", "F12", 0),
        ] {
            assert_eq!(
                name.parse::<NamedKey>().unwrap(),
                NamedKey {
                    key: key.into(),
                    code: code.into(),
                    modifiers
                }
            );
        }
    }

    #[test]
    fn a_guarded_batch_writes_each_escape_alone_and_never_before_another_key() {
        let shape = |names: &[&str]| {
            let keys: Vec<NamedKey> = names.iter().map(|name| name.parse().unwrap()).collect();
            guarded_writes(&keys)
                .into_iter()
                .map(|write| match write {
                    Write::Typed(key) => format!("typed {}", key.code),
                    Write::Guarded(keys) => {
                        let codes: Vec<_> = keys.iter().map(|key| key.code.as_str()).collect();
                        format!("guarded {}", codes.join(" "))
                    }
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(shape(&["Down", "Enter"]), ["guarded ArrowDown Enter"]);
        // In one write Escape then Enter would be Alt+Enter: a newline, not a
        // submit, and a draft that blocks every later guarded send.
        assert_eq!(
            shape(&["Escape", "Enter"]),
            ["typed Escape", "guarded Enter"]
        );
        assert_eq!(
            shape(&["Esc", "Up", "Enter"]),
            ["typed Escape", "guarded ArrowUp Enter"]
        );
        assert_eq!(
            shape(&["Up", "M-Escape", "Escape", "Down", "Enter", "Escape"]),
            [
                "guarded ArrowUp",
                "typed Escape",
                "typed Escape",
                "guarded ArrowDown Enter",
                "typed Escape"
            ]
        );
    }

    #[test]
    fn rejects_ambiguous_literal_and_incomplete_names() {
        for name in [
            "", "C-", "Ctrl+", "Ctrl+C-c", "hello", "F13", "\x1b[A", "Cmd+c",
        ] {
            assert!(name.parse::<NamedKey>().is_err(), "accepted {name:?}");
        }
    }
}
