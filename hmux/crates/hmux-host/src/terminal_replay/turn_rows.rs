//! Only the status slot above an identified, empty editor. Never look for
//! a spinner in arbitrary text. Rows are zero-based, as is the top rule.
use ProgramStatusState::{Done, Error, Idle, Working};
use hmux_session_protocol::{AgentProvider, ProgramStatusState};

pub(super) fn read(
    provider: AgentProvider,
    width: u16,
    top: u16,
    row: impl Fn(u16) -> Option<(String, bool)>,
) -> Option<ProgramStatusState> {
    let mut above = (0..top).rev().map(row);
    let (line, red) = above.next()??;
    match provider {
        AgentProvider::Cline => {
            // OpenTUI reserves columns 0..3. Only the last action counts.
            // Answer continuations and command output start in column 3 or
            // later. A previous star above a user message is never current.
            // The queue sits between the editor and the action. Its text
            // never supplies the marker, even when a queued prompt quotes it.
            let queued = line.starts_with("╰─") && line.ends_with("─╯");
            let mut action = (line, red);
            if queued {
                let controls = above.next()??.0;
                controls.strip_prefix("│ Enter with empty input to steer first ")?;
                loop {
                    let item = above.next()??.0;
                    item.strip_prefix("│ ")?;
                    if item.starts_with("│ Queued messages:") {
                        break;
                    }
                }
                let border = above.next()??.0;
                border.strip_prefix("╭─")?.strip_suffix("─╮")?;
                action = above.next()??;
            }
            while action.0.is_empty() || action.0.starts_with("   ") {
                action = above.next()??;
            }
            let body = action.0.strip_prefix(' ')?;
            let marker = body.chars().next()?;
            let text = body.strip_prefix(marker)?.strip_prefix(' ')?;
            match marker {
                '⠋' | '⠙' | '⠹' | '⠸' | '⠼' | '⠴' | '⠦' | '⠧' | '⠇' | '⠏' => {
                    Some(Working)
                }
                '❯' => Some(ProgramStatusState::Blocked),
                '*' if queued => Some(ProgramStatusState::Blocked),
                '*' if action.1 && text.starts_with("Error: ") => Some(Error),
                '*' => Some(Done),
                _ => None,
            }
        }
        AgentProvider::Continue => {
            if line == " Interrupted by user - Press enter to continue" {
                return Some(Idle);
            }
            if line.is_empty() {
                return Some(if above.next()??.0.starts_with("Error: ") {
                    Error
                } else {
                    Done
                });
            }
            let (spinner, clock) = line.strip_prefix(' ')?.split_once("  ( ")?;
            let (elapsed, hint) = clock.split_once(" • esc to interrupt")?;
            (spinner.chars().count() == 3
                && spinner
                    .chars()
                    .all(|c| ('\u{2800}'..='\u{28ff}').contains(&c))
                && duration(elapsed)
                && matches!(hint, " )" | " • ctrl+b to background )"))
            .then_some(Working)
        }
        AgentProvider::CommandCode => {
            if line.is_empty() {
                // The duration is optional, including after a quick failure.
                let (mut last, _) = above.next()??;
                if let Some(time) = last.strip_prefix("✻ Worked for ") {
                    if !duration(time) {
                        return None;
                    }
                    if !above.next()??.0.is_empty() {
                        return None;
                    }
                    let Some(previous) = above.next() else {
                        return Some(Done);
                    };
                    last = previous?.0;
                }
                if last == "  https://commandcode.ai/discord" {
                    let (mut retry, _) = above.next()??;
                    if retry == "  contact support:" {
                        retry = above.next()??.0;
                    }
                    // Only the program's warning starts at the left edge.
                    if retry.starts_with("  Type \"continue\" to try again.")
                        && above.next()??.0.is_empty()
                        && above.next()??.0.starts_with("⚠ Error: ")
                    {
                        return Some(Error);
                    }
                }
                return Some(Done);
            }
            let progress = if line.starts_with("  ⎿  Tip: ") {
                above.next()??.0
            } else {
                line
            };
            let body = progress
                .strip_prefix(' ')?
                .strip_prefix(['·', '✧', '⌘', '◇', '☆', '○'])?
                .strip_prefix(' ')?;
            let (action, details) = body.split_once("  ")?;
            if action.is_empty() {
                return None;
            }
            // At 60 columns only the token count fits after the action.
            if width == 60 && action.ends_with('…') && digits(details) {
                return Some(Working);
            }
            let (elapsed, tokens) = details
                .strip_prefix("esc to interrupt • ")?
                .split_once(" • ↓ ")?;
            (duration(elapsed) && digits(tokens)).then_some(Working)
        }
        _ => None,
    }
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn duration(text: &str) -> bool {
    text.strip_suffix('s').is_some_and(|value| {
        value
            .split_once("m ")
            .map_or_else(|| digits(value), |(m, s)| digits(m) && digits(s))
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use AgentProvider::{Cline, CommandCode, Continue};
    use ProgramStatusState::{Done, Error, Idle, Working};

    // Linux PTY against a loopback model, Cline 3.0.77, Continue 1.5.47
    // and Command Code 1.100.3. The header gives case, ms from spawn,
    // zero-based top rule of the editor and observation. Only the relevant
    // rows above the rule are stored, numbered, with blank rows omitted.
    pub(crate) struct Frame {
        pub case: &'static str,
        pub ms: u64,
        pub rows: Vec<&'static str>,
        pub observation: &'static str,
    }

    impl Frame {
        pub fn width(&self) -> u16 {
            if self.case.ends_with("narrow") {
                60
            } else {
                80
            }
        }
    }

    pub(crate) fn frames(provider: AgentProvider) -> impl Iterator<Item = Frame> {
        let recording = match provider {
            Cline => include_str!("tests/recorded/cline-turns.txt"),
            Continue => include_str!("tests/recorded/continue-turns.txt"),
            CommandCode => include_str!("tests/recorded/command-code-turns.txt"),
            _ => unreachable!(),
        };
        recording.split("@ ").skip(1).map(|section| {
            let mut lines = section.lines();
            let mut header = lines.next().unwrap().split_ascii_whitespace();
            let case = header.next().unwrap();
            let ms = header.next().unwrap().parse().unwrap();
            let mut rows = vec![""; header.next().unwrap().parse().unwrap()];
            let observation = header.next().unwrap();
            for line in lines {
                let (index, text) = line.split_once(' ').unwrap();
                rows[index.parse::<usize>().unwrap()] = text;
            }
            Frame {
                case,
                ms,
                rows,
                observation,
            }
        })
    }

    #[test]
    fn recorded_turns_use_only_the_gutter_or_status_slot_next_to_the_editor() {
        for provider in [Cline, Continue, CommandCode] {
            for frame in frames(provider) {
                let status = read(provider, frame.width(), frame.rows.len() as u16, |i| {
                    // Cline prints a red star for a model error, blue for
                    // an answer with exactly the same words.
                    Some((frame.rows[usize::from(i)].into(), frame.case == "error"))
                });
                let expected = match frame.observation {
                    "work" => Some(Working),
                    "error" => Some(Error),
                    "cancel" if provider == Continue => Some(Idle),
                    "gap" if provider == Cline => Some(ProgramStatusState::Blocked),
                    "done" | "cancel" | "resume" | "gap" => Some(Done),
                    "clipped" => None,
                    other => panic!("{other}"),
                };
                assert_eq!(
                    status, expected,
                    "{provider:?} {} {}ms",
                    frame.case, frame.ms
                );
            }
        }
    }

    #[test]
    fn unknown_rows_and_status_text_in_the_answer_cannot_report_work() {
        for (provider, text) in [
            (Cline, " ⠙ Thinking... (esc to cancel)"),
            (Continue, " ⣿⣿⣿  ( 1s • esc to interrupt )"),
            (CommandCode, " ◇ Tracing…  esc to interrupt • 1s • ↓ 2"),
        ] {
            let rows = [text, " ❯ another prompt", "new status format"];
            assert_eq!(
                read(provider, 80, 3, |i| Some((
                    rows[usize::from(i)].into(),
                    false
                ))),
                None
            );
        }
    }
}
