//! Oh My Pi 15.5.0 replaces its editor with a selector or a response
//! field. Read up from the last rule, never from text in the transcript.
//! 19.8.15 reports these dialogs itself (OSC 7501).
use hmux_session_protocol::ProgramStatusBlockedKind;

pub(super) fn read(
    (height, width): (u16, u16),
    (cursor, column): (u16, u16),
    row: impl Fn(u16) -> Option<String>,
) -> Option<ProgramStatusBlockedKind> {
    // omp leaves the hidden cursor at the right edge of the last row
    // repainted (usually the spinner). Clearing a longer selector can
    // also leave it at column zero of the bottom rule.
    if column != width.checked_sub(1)? && column != 0 {
        return None;
    }
    let rule = "─".repeat(usize::from(width));
    let mut rows = (0..height).rev();
    let bottom = loop {
        let i = rows.next()?;
        let line = row(i)?;
        if !line.trim_end().is_empty() {
            if line != rule || cursor > i || (column == 0 && cursor != i) {
                return None;
            }
            break i;
        }
    };
    // Between paints the selector itself, its title or the spinner
    // above it owns the cursor. The spinner's verb varies by tool.
    let spinner = row(cursor)?;
    let spinner = spinner.trim_end().ends_with(" ⟦esc⟧")
        && matches!(
            spinner.strip_prefix(' ').and_then(|s| s.chars().next()),
            Some('\u{2800}'..='\u{28ff}')
        );
    let mut above = (0..bottom)
        .rev()
        .map(|i| row(i).map(|s| s.trim_end().to_owned()));
    if !above.next()??.is_empty() {
        return None;
    }
    let controls = above.next()??;
    if !above.next()??.is_empty() {
        return None;
    }
    let last = above.next()??;
    match controls.as_str() {
        " enter submit  esc cancel  ctrl+g external editor" => {
            // The free-text field opened by Other.
            ((spinner || cursor >= bottom.checked_sub(4)?)
                && last.starts_with("> ")
                && above.next()??.is_empty()
                && above.next()?? == " Enter your response:"
                && above.next()??.is_empty()
                && above.next()?? == rule)
                .then_some(ProgramStatusBlockedKind::Question)
        }
        " up/down navigate  enter select  esc cancel" if last != rule => {
            let first = above.next()??;
            if !matches!(
                (first.as_str(), last.as_str()),
                (" ❯ Approve", "   Deny") | ("   Approve", " ❯ Deny")
            ) || !above.next()??.is_empty()
            {
                return None;
            }
            // A multiline command can scroll the top rule off a short pane.
            // When present, the title sits two rows below that rule.
            let mut title = None;
            while let Some(line) = above.next() {
                let line = line?;
                if line == rule {
                    if title != Some(above.len() + 2) {
                        return None;
                    }
                    break;
                }
                if !line.is_empty() {
                    title = line.starts_with(" Allow tool: ").then_some(above.len());
                }
            }
            let title = title?;
            (spinner || usize::from(cursor) >= title)
                .then_some(ProgramStatusBlockedKind::Permission)
        }
        " up/down navigate  enter select  esc cancel"
        | " up/down navigate  enter select  ←/→ question  esc cancel"
            if last == rule =>
        {
            // ask outlines the options, including its free-text alternative.
            let mut selected = 0;
            let mut other = false;
            loop {
                let line = above.next()??;
                if line == rule {
                    let title = above.len().saturating_sub(2);
                    return (selected == 1 && other && (spinner || usize::from(cursor) >= title))
                        .then_some(ProgramStatusBlockedKind::Question);
                }
                let option = line.strip_prefix('│')?.strip_suffix('│')?.trim_end();
                let label = if let Some(label) = option.strip_prefix("❯ ") {
                    selected += 1;
                    label
                } else {
                    option.strip_prefix("  ")?
                };
                other |= label == "Other (type your own)";
            }
        }
        _ => None,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use ProgramStatusBlockedKind::{Permission, Question};

    pub(crate) const LEGACY: &str = include_str!("tests/recorded/omp-15.5.0.txt");
    pub(crate) const REPORTING: &str = include_str!("tests/recorded/omp-19.8.15.txt");

    pub(crate) struct Frame {
        pub case: &'static str,
        pub alternate: bool,
        pub name: &'static str,
        pub ms: u64,
        pub size: (u16, u16),
        pub cursor: (u16, u16),
        pub hidden: bool,
        pub rows: Vec<&'static str>,
        pub expected: Option<ProgramStatusBlockedKind>,
        pub osc: String,
    }

    // A Linux PTY with bracketed paste. Each case
    // starts a new process. Times are ms from launch. The OSCs since the
    // previous sample precede the screen, with their original terminators.
    pub(crate) fn frames(recording: &'static str) -> Vec<Frame> {
        let mut frames = Vec::new();
        let mut osc = String::new();
        let mut case = "";
        let mut lines = recording.lines().peekable();
        while let Some(header) = lines.next() {
            if let Some(next) = header.strip_prefix("@ ") {
                case = next;
                osc.clear();
                continue;
            }
            let (time, rest) = header.split_once(' ').unwrap();
            let ms = time.parse().unwrap();
            let (name, value) = rest.split_once(' ').unwrap();
            if matches!(name, "BEL" | "ST") {
                let end = if name == "BEL" { "\x07" } else { "\x1b\\" };
                osc.push_str(&format!("\x1b]{value}{end}"));
                continue;
            }
            let mut fields = value.split_whitespace();
            let mut number = || fields.next().unwrap().parse::<u16>().unwrap();
            let (width, height, x, y) = (number(), number(), number(), number());
            let hidden = fields.next().unwrap() == "hidden";
            let expected = match fields.next().unwrap() {
                "permission" => Some(Permission),
                "question" => Some(Question),
                "none" => None,
                _ => panic!("{header}"),
            };
            let alternate = fields.next().unwrap() == "alternate";
            let mut rows = vec![""; usize::from(height)];
            while let Some(line) = lines.next_if(|line| line.starts_with(':')) {
                let (index, text) = line[1..].split_once(' ').unwrap();
                rows[index.parse::<usize>().unwrap()] = text;
            }
            frames.push(Frame {
                case,
                alternate,
                name,
                ms,
                size: (height, width),
                cursor: (y, x),
                hidden,
                rows,
                expected,
                osc: std::mem::take(&mut osc),
            });
        }
        frames
    }

    #[test]
    fn only_legacy_dialogs_are_read_from_the_screen() {
        for recording in [LEGACY, REPORTING] {
            for frame in frames(recording) {
                let row = |i: u16| Some(frame.rows[usize::from(i)].to_owned());
                let expected = if recording == LEGACY {
                    frame.expected
                } else {
                    None
                };
                let actual = read(frame.size, frame.cursor, row);
                assert_eq!(actual, expected, "{} at {} ms", frame.name, frame.ms);
                if actual.is_some() {
                    assert!(frame.hidden && !frame.osc.contains("7501;"));
                    assert_eq!(read(frame.size, (0, 0), row), None);
                    assert_eq!(read(frame.size, (0, frame.size.1 - 1), row), None);
                    if frame.expected == Some(Permission) {
                        assert_eq!(
                            read(frame.size, frame.cursor, |i| {
                                Some(row(i)?.replace(" Allow tool: ", " See tool: "))
                            }),
                            None
                        );
                    }
                    assert_eq!(
                        read(frame.size, frame.cursor, |i| {
                            Some(row(i)?.replace("esc cancel", "changed"))
                        }),
                        None
                    );
                }
            }
        }
    }
}
