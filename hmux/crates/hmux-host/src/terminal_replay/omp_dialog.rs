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
    let line = |i| row(i).map(|s| s.trim_end().to_owned());
    let mut above = (0..height).rev().map(line);
    let rule = above.find(|s| s.as_deref() != Some(""))??;
    let bottom = above.len();
    let edge = rule.chars().next()?;
    if usize::from(cursor) > bottom
        || (column == 0 && usize::from(cursor) != bottom)
        || !matches!(edge, '─' | '-')
        || rule != edge.to_string().repeat(usize::from(width))
        || !above.next()??.is_empty()
    {
        return None;
    }

    // The same controls wrap at word boundaries between two blank rows.
    let lines = above
        .by_ref()
        .take_while(|s| s.as_deref() != Some(""))
        .collect::<Option<Vec<_>>>()?;
    let controls = lines
        .iter()
        .rev()
        .flat_map(|s| s.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ");
    // Match the border, selection and spinner to one symbol preset.
    // The spinner's verb varies by tool.
    let dots = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏";
    let presets = [
        ('─', '│', "❯ ", " ⟦esc⟧", dots),
        ('─', '│', "\u{f054} ", " ⟨esc⟩", dots),
        ('-', '|', "> ", " [esc]", r"-\|/"),
    ];
    // A tick repaints only the first row of a wrapped intent. Check both
    // ends of the cursor's paragraph. Joining with spaces also permits the
    // escape marker on a line of its own.
    let nonblank = |i| line(i).filter(|s| !s.is_empty());
    let spinner = |frames: &str, esc: &str| {
        let mut up = (0..=cursor).rev().map_while(nonblank);
        let down = (cursor..height).map_while(nonblank);
        up.any(|s| {
            s.strip_prefix(' ')
                .is_some_and(|s| s.starts_with(|c| frames.contains(c)))
        }) && down
            .last()
            .is_some_and(|s| s.ends_with(esc) || s == esc.trim_start())
    };
    let cursor = usize::from(cursor);
    presets
        .into_iter()
        .find_map(|(bar, side, arrow, esc, frames)| {
            if edge != bar {
                return None;
            }
            let in_box = |top| cursor >= top || spinner(frames, esc);
            let mut above = above.clone();
            let mut last = above.next()??;
            match controls.as_str() {
                "enter submit esc cancel ctrl+g external editor" => {
                    let end = above.len();
                    while last.is_empty() || last.starts_with("  ") {
                        last = above.next()??;
                    }
                    // A blank first line loses the space after the prompt.
                    (in_box(above.len())
                        && (last.starts_with("> ") || (last == ">" && above.len() < end))
                        && above.next()??.is_empty()
                        && above.next()?? == " Enter your response:"
                        && above.next()??.is_empty()
                        && above.next()?? == rule)
                        .then_some(ProgramStatusBlockedKind::Question)
                }
                "up/down navigate enter select esc cancel" if last != rule => {
                    let first = above.next()??;
                    let choices = above.len();
                    let approve = first == format!(" {arrow}Approve") && last == "   Deny";
                    let deny = first == "   Approve" && last == format!(" {arrow}Deny");
                    if !(approve || deny) || !above.next()??.is_empty() {
                        return None;
                    }
                    // A long preview can push both the rule and title offscreen.
                    // If the rule is visible, the title must be two rows below it.
                    let mut title = None;
                    while let Some(line) = above.next() {
                        let line = line?;
                        if line == rule {
                            let top = above.len() + 2;
                            return (title == Some(top) && in_box(top))
                                .then_some(ProgramStatusBlockedKind::Permission);
                        }
                        if !line.is_empty() {
                            title = line.starts_with(" Allow tool: ").then_some(above.len());
                        }
                    }
                    (cursor >= choices).then_some(ProgramStatusBlockedKind::Permission)
                }
                "up/down navigate enter select esc cancel"
                | "up/down navigate enter select ←/→ question esc cancel"
                    if last == rule =>
                {
                    let top = question_top(above, &rule, side, arrow)?;
                    in_box(top).then_some(ProgramStatusBlockedKind::Question)
                }
                _ => None,
            }
        })
}

fn question_top(
    mut above: impl ExactSizeIterator<Item = Option<String>>,
    rule: &str,
    side: char,
    arrow: &str,
) -> Option<usize> {
    // On a short pane the list can extend all the way up to row zero.
    let bottom = above.len();
    let mut selected = 0;
    while let Some(line) = above.next() {
        let line = line?;
        if line == rule {
            break;
        }
        let option = line.strip_prefix(side)?.strip_suffix(side)?.trim_end();
        let label = if let Some(label) = option.strip_prefix(arrow) {
            selected += 1;
            label
        } else {
            option.strip_prefix("  ")?
        };
        // Scrolling can hide Other. Only the last row can be a counter.
        if above.len() + 1 == bottom && label != "Other (type your own)" {
            counter(option)?;
        }
    }
    (selected == 1).then(|| above.len().saturating_sub(2))
}

fn counter(option: &str) -> Option<()> {
    let label = option.strip_prefix("  ")?;
    let (n, m) = label
        .strip_prefix('(')?
        .strip_suffix(')')?
        .split_once('/')?;
    let (n, m) = (n.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
    (n > 0 && n <= m && label == format!("({n}/{m})")).then_some(())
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
                assert_eq!(
                    actual, expected,
                    "{} {} at {} ms",
                    frame.case, frame.name, frame.ms
                );
                if frame.name == "copy" {
                    // Even at the cursor position of a live dialog, a transcript
                    // copy is followed by the editor, not a selector footer.
                    assert_eq!(
                        read(frame.size, (frame.size.0 - 1, frame.size.1 - 1), row),
                        None
                    );
                }
                if actual.is_some() {
                    assert!(frame.hidden && !frame.osc.contains("7501;"));
                    assert_eq!(read(frame.size, (0, 0), row), None);
                    // In ten rows the list itself starts on row zero.
                    let top = (frame.case == "list10").then_some(Question);
                    assert_eq!(read(frame.size, (0, frame.size.1 - 1), row), top);
                    let changed = |from: &str, to: &str| {
                        read(frame.size, frame.cursor, |i| {
                            Some(row(i)?.replace(from, to))
                        })
                    };
                    assert_eq!(changed("cancel", "changed"), None);
                    if frame.case == "response40" && frame.name == "long" {
                        // The last ten rows still show the prompt but no title or top rule.
                        assert_eq!(read((10, 40), (9, 39), |i| row(i + 14)), None);
                    }
                    if frame.case.starts_with("intent") {
                        let (y, x) = frame.cursor;
                        assert_eq!(read(frame.size, (y + 1, x), row), expected);
                        assert_eq!(read(frame.size, (y + 2, x), row), None);
                        assert_eq!(changed("⟦esc⟧", ""), None);
                    }
                    if frame.expected == Some(Permission) {
                        let rule = frame.rows.iter().rfind(|line| !line.is_empty()).unwrap();
                        let clipped = frame.rows.iter().filter(|line| *line == rule).count() == 1;
                        assert_eq!(
                            changed(" Allow tool: ", " See tool: "),
                            clipped.then_some(Permission)
                        );
                        assert_eq!(changed("Deny", "Skip"), None);
                    }
                    if frame.case == "list" && frame.name == "first" {
                        let ordinary = |i| {
                            Some(
                                row(i)?
                                    .replace("Option 2", "(1/2)   ")
                                    .replace("(1/15)", "Violet"),
                            )
                        };
                        assert_eq!(read(frame.size, frame.cursor, ordinary), None);
                        for invalid in ["(16/15)", "(+1/15)", "(1/0)"] {
                            assert_eq!(changed("(1/15)", invalid), None, "{invalid}");
                        }
                    }
                }
            }
        }
    }
}
