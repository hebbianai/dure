use hmux_client::TerminalSurfaceAttachment;
use serde_json::{Value, json};
use std::str::FromStr;
use std::time::{Duration, Instant};
use terminal_state_protocol::{KeyInputIntent, encodes_lone_escape, input_receipt};

pub(super) const CAPABILITY: &str = "semantic_key_input_v1";
/// `command-input --key … --draft-guard-wait-ms` writes each submitting key,
/// with the keys before it, as one draft-guarded Host transaction where the
/// target Host negotiates it.
pub(super) const DRAFT_GUARDED_CAPABILITY: &str = "draft_guarded_key_input_v1";
/// It also guards a digit after the last submitting key, which chooses an
/// option on its own (#2201): the keys through the last one are one more
/// draft-guarded transaction.
pub(super) const DRAFT_GUARDED_OPTION_CAPABILITY: &str = "draft_guarded_option_key_input_v1";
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

impl NamedKey {
    /// Whether this key submits what stands at the prompt as Enter does:
    /// Enter with any modifiers, and Ctrl+M and Ctrl+J, which a terminal
    /// without key reporting sends as the same byte. `dure send-keys` asks
    /// for the guard on the same keys.
    fn submits(&self) -> bool {
        self.code == "Enter"
            || (self.modifiers & 4 != 0 && matches!(self.code.as_str(), "KeyM" | "KeyJ"))
    }

    /// Whether this key chooses an option in a dialog: a submitting key,
    /// which confirms the one selected, or a digit with any modifiers, which
    /// picks its numbered option without Enter, as Claude Code's dialogs
    /// take `1`. `dure send-keys` asks for the guard on the same keys.
    fn chooses_option(&self) -> bool {
        self.submits() || self.code.starts_with("Digit")
    }
}

/// What a person waits on while the guard refuses.
const WAITING_FOR_USER: &str = "the target terminal is waiting for its user (unsubmitted typed \
     input, or an open question, approval prompt or other dialog)";

/// Writes one ordered key batch and reports each key's record. Without
/// `draft_guard` every key is its own write, as a person types them. With it,
/// on a Host that can guard them, the keys through each key that chooses an
/// option are draft-guarded transactions ([`guarded_writes`]), which every
/// key in one reports: each waits up to that long (shared by the batch)
/// while the terminal is the person's, then refuses with nothing of it
/// written. Keys after the last such key are written as typed. A key that
/// encodes a lone ESC cannot precede another key in one write (see
/// [`terminal_state_protocol::encodes_lone_escape`]), so a batch with one
/// before a key that chooses an option is refused before anything is
/// written. A batch that is one write is `atomic`. A Host that cannot guard
/// the batch gets every key as typed, and the report says
/// `draftGuarded: false`.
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
    let mut report = json!({"schemaVersion": 1, "ok": false,
        "receipt": {"terminalEpoch": terminal_epoch, "keys": []}});
    if draft_guard.is_some() {
        report["receipt"]["draftGuarded"] = guarded.is_some().into();
    }
    if let Some(index) = guarded
        .as_ref()
        .and_then(|_| lone_escape_before_choice(&keys))
    {
        report["error"] = json!({"code": "hmux_key_input_escape_before_submit",
            "message": format!(
                "Key {index} encodes a lone ESC, which a program reads together with the next \
                 key (Escape then Enter as Alt+Enter), so it cannot go before Enter or a digit \
                 in one guarded write. Send the keys through it first, then the rest; nothing \
                 was written."
            ),
            "keyIndex": index, "keyDeliveryState": "not_written", "deliveryState": "not_written"});
        return report;
    }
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
        let index = receipts.len();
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
                        let message = if error.code() != "hmux_input_draft_pending" {
                            error.to_string()
                        } else if index == 0 {
                            format!("Nothing was written: {WAITING_FOR_USER}.")
                        } else {
                            format!(
                                "Nothing from keyIndex {index} on was written: {WAITING_FOR_USER}."
                            )
                        };
                        KeyFailure::new(error.code(), message, state)
                    }),
            ),
        };
        match sent {
            Ok(receipt) => receipts.extend(std::iter::repeat_n(written_record(&receipt), count)),
            Err(failure) => {
                let partial = failure.state == "not_written" && index > 0;
                let message = if partial {
                    format!(
                        "{} The {index} key(s) before keyIndex {index} were written; send only \
                         the keys from keyIndex {index} on again.",
                        failure.message
                    )
                } else {
                    failure.message
                };
                error = Some(
                    json!({"code": failure.code, "message": message, "keyIndex": index,
                    "keyDeliveryState": failure.state,
                    "deliveryState": if partial { "partial" } else { failure.state }}),
                );
                break;
            }
        }
    }
    report["ok"] = error.is_none().into();
    report["receipt"]["keys"] = receipts.into();
    if wait.is_some() && atomic && error.is_none() {
        report["receipt"]["atomic"] = true.into();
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
    /// Keys ending in one that chooses an option, written as one
    /// draft-guarded Host transaction.
    Guarded(Vec<KeyInputIntent>),
}

/// A guarded batch's writes: each submitting key with the keys before it is
/// one guarded write, which ends in its own submit, so the Host folds it as
/// edits then a submit and it leaves no draft behind. After the last one,
/// the keys through the last digit are one more guarded write. It leaves
/// its keys unsubmitted, as typed keys would, so it is the batch's last
/// guarded write, and none of the batch waits behind its own keys. The keys
/// after it are written as typed.
fn guarded_writes(keys: &[NamedKey]) -> Vec<Write> {
    let mut writes = Vec::new();
    let mut run = Vec::new();
    for key in keys {
        run.push(key.clone());
        if key.submits() {
            writes.push(Write::Guarded(
                run.drain(..).map(KeyInputIntent::from).collect(),
            ));
        }
    }
    if let Some(last) = run.iter().rposition(NamedKey::chooses_option) {
        writes.push(Write::Guarded(
            run.drain(..=last).map(KeyInputIntent::from).collect(),
        ));
    }
    writes.extend(run.into_iter().map(Write::Typed));
    writes
}

/// The first key that encodes a lone ESC and would share a guarded write
/// with a key after it: a key that chooses an option follows it.
fn lone_escape_before_choice(keys: &[NamedKey]) -> Option<usize> {
    keys.iter().enumerate().position(|(index, key)| {
        encodes_lone_escape(&KeyInputIntent::from(key.clone()))
            && keys[index + 1..].iter().any(NamedKey::chooses_option)
    })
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
    fn a_guarded_batch_ends_each_guarded_write_in_a_key_that_chooses_an_option() {
        let parse = |names: &[&str]| -> Vec<NamedKey> {
            names.iter().map(|name| name.parse().unwrap()).collect()
        };
        let shape = |names: &[&str]| {
            guarded_writes(&parse(names))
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
        assert_eq!(
            shape(&["y", "Enter", "n", "Enter"]),
            ["guarded KeyY Enter", "guarded KeyN Enter"]
        );
        assert_eq!(
            shape(&["Up", "Up", "Enter", "Down", "C-c"]),
            [
                "guarded ArrowUp ArrowUp Enter",
                "typed ArrowDown",
                "typed KeyC"
            ]
        );
        assert_eq!(
            shape(&["a", "Shift+Enter", "b", "C-m", "C-j"]),
            ["guarded KeyA Enter", "guarded KeyB KeyM", "guarded KeyJ"]
        );
        assert_eq!(
            shape(&["Escape", "Down"]),
            ["typed Escape", "typed ArrowDown"]
        );

        // A digit picks an option without Enter: the keys through the last
        // one after the last submit are the batch's last guarded write.
        assert_eq!(shape(&["1"]), ["guarded Digit1"]);
        assert_eq!(
            shape(&["Down", "2", "Up"]),
            ["guarded ArrowDown Digit2", "typed ArrowUp"]
        );
        assert_eq!(shape(&["3", "Enter"]), ["guarded Digit3 Enter"]);
        assert_eq!(
            shape(&["y", "Enter", "1", "Down", "Shift+2", "C-c"]),
            [
                "guarded KeyY Enter",
                "guarded Digit1 ArrowDown Digit2",
                "typed KeyC"
            ]
        );

        // A lone ESC before a key that chooses an option would read as Alt
        // plus the next key in its guarded write; after the last one it goes
        // as typed.
        for (names, index) in [
            (&["Escape", "Up", "Enter"][..], Some(0)),
            (&["y", "Enter", "n", "M-Escape", "Enter"][..], Some(3)),
            (&["C-3", "Enter"][..], Some(0)),
            (&["Escape", "1"][..], Some(0)),
            (&["Enter", "Escape"][..], None),
            (&["1", "Escape"][..], None),
            (&["Down", "3", "Enter"][..], None),
        ] {
            assert_eq!(lone_escape_before_choice(&parse(names)), index, "{names:?}");
        }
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
