//! Only the status slot above an identified editor. Never look for
//! a spinner in arbitrary text. Rows are zero-based, as is the top rule.
use ProgramStatusState::{Done, Error, Idle, Working};
use hmux_session_protocol::{AgentProvider, ProgramStatusState};

pub(super) fn read(
    provider: AgentProvider,
    top: u16,
    row: impl Fn(u16) -> Option<(String, bool)>,
) -> Option<ProgramStatusState> {
    parse(provider, top, row, |_, _| {})
}

/// Compare all the rows above the editor, replacing only verified animation
/// with the tool text or token count that can change as work progresses.
pub(super) fn working_transcript(
    provider: AgentProvider,
    top: u16,
    row: impl Fn(u16) -> Option<String>,
) -> Option<u64> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut transcript = DefaultHasher::new();
    let mut status = 0..0;
    let state = parse(
        provider,
        top,
        |index| Some((row(index)?, false)),
        |rows, progress| {
            status = rows;
            progress.hash(&mut transcript);
        },
    )?;
    if state != Working || status.is_empty() {
        return None;
    }
    for index in 0..top {
        if !status.contains(&usize::from(index)) {
            row(index)?.hash(&mut transcript);
        }
    }
    Some(transcript.finish())
}

fn parse(
    provider: AgentProvider,
    top: u16,
    row: impl Fn(u16) -> Option<(String, bool)>,
    working: impl FnOnce(std::ops::Range<usize>, &str),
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
                    working(above.len()..above.len() + 1, text);
                    Some(Working)
                }
                '*' if queued => None,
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
            .then_some(())?;
            working(above.len()..above.len() + 1, "");
            Some(Working)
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
            let end = above.len() + 1;
            // A long action (notably automatic compaction) can wrap the
            // elapsed time and token count together onto the next line.
            let wrapped = progress
                .strip_prefix('•')
                .and_then(|rest| rest.split_once("•↓"));
            let progress = if wrapped.is_some() {
                &above.next()??.0
            } else {
                &progress
            };
            let body = progress
                .strip_prefix(' ')?
                .strip_prefix(['·', '✧', '⌘', '◇', '☆', '○'])?
                .strip_prefix(' ')?;
            let (action, details) = body.split_once("  ")?;
            if action.is_empty() {
                return None;
            }
            let tokens = if let Some((elapsed, tokens)) = wrapped {
                (details == "esc to interrupt" && duration(elapsed)).then_some(tokens)?
            } else if token_count(details) {
                // Ink drops the clock and interrupt hint when they won't fit.
                details
            } else {
                let (elapsed, tokens) = details
                    .strip_prefix("esc to interrupt • ")?
                    .split_once(" • ↓ ")?;
                duration(elapsed).then_some(tokens)?
            };
            token_count(tokens).then_some(())?;
            working(above.len()..end, tokens);
            Some(Working)
        }
        _ => None,
    }
}

fn token_count(text: &str) -> bool {
    let Some(short) = text.strip_suffix('k') else {
        return digits(text);
    };
    short.split_once('.').map_or_else(
        || digits(short),
        |(whole, fraction)| digits(whole) && fraction.len() == 1 && digits(fraction),
    )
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
    // zero-based top rule of the editor and observation, then an optional
    // draft. The first line may give an input or resize and its time.
    // Numbered rows omit blank lines and stop at the top rule.
    pub(crate) struct Frame {
        pub case: &'static str,
        pub ms: u64,
        pub rows: Vec<&'static str>,
        pub observation: &'static str,
        pub draft: Option<&'static str>,
        pub event: Option<(&'static str, u64)>,
    }

    impl Frame {
        pub fn width(&self) -> u16 {
            if matches!(self.event, Some(("resize", _))) {
                72
            } else {
                Self::case_width(self.case)
            }
        }

        pub fn case_width(case: &str) -> u16 {
            if let Some(width) = case.strip_prefix("width-") {
                width.parse().unwrap()
            } else if case.ends_with("narrow") {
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
            let mut header = lines.next().unwrap().splitn(5, ' ');
            let case = header.next().unwrap();
            let ms = header.next().unwrap().parse().unwrap();
            let mut rows = vec![""; header.next().unwrap().parse().unwrap()];
            let observation = header.next().unwrap();
            let mut event = None;
            for line in lines {
                let (index, text) = line.split_once(' ').unwrap();
                match index {
                    "ctrl-c" | "escape" | "resize" => event = Some((index, text.parse().unwrap())),
                    _ => rows[index.parse::<usize>().unwrap()] = text,
                }
            }
            Frame {
                case,
                ms,
                rows,
                observation,
                draft: header.next(),
                event,
            }
        })
    }

    #[test]
    fn recorded_turns_use_only_the_gutter_or_status_slot_next_to_the_editor() {
        for provider in [Cline, Continue, CommandCode] {
            for frame in frames(provider) {
                let status = read(provider, frame.rows.len() as u16, |i| {
                    // Cline prints a red star for a model error, blue for
                    // an answer with exactly the same words.
                    Some((frame.rows[usize::from(i)].into(), frame.case == "error"))
                });
                let expected = match frame.observation {
                    "work" => Some(Working),
                    "error" => Some(Error),
                    "cancel" if provider == Continue => Some(Idle),
                    "gap" if provider == Cline => None,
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
                read(provider, 3, |i| Some((rows[usize::from(i)].into(), false))),
                None
            );
        }
    }

    #[test]
    fn quiet_clock_still_sees_tokens_and_tool_text() {
        let sample = |provider, line: &str| {
            working_transcript(provider, 1, |_| Some(line.to_owned())).unwrap()
        };
        assert_ne!(sample(Cline, " ⠋ one"), sample(Cline, " ⠋ two"));
        assert_ne!(
            sample(CommandCode, " ☆ Drafting…  esc to interrupt • 22s • ↓ 0"),
            sample(CommandCode, " ☆ Drafting…  esc to interrupt • 22s • ↓ 2")
        );
    }
}
