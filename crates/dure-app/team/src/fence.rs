//! A response's ordinary lines and fenced blocks, read from the start so a
//! shorter fence shown inside a block never opens or closes another one.

pub enum Part<'a> {
    Line(&'a str),
    Block {
        before: &'a str,
        info: &'a str,
        body: &'a str,
    },
    Unclosed,
}

pub fn parts(text: &str) -> impl Iterator<Item = Part<'_>> {
    let mut lines = text.split_inclusive('\n');
    let mut at = 0;
    std::iter::from_fn(move || {
        let line = lines.next()?;
        let start = at;
        at += line.len();
        let Some(open) = Fence::of(line) else {
            return Some(Part::Line(line.trim_end_matches(['\n', '\r'])));
        };
        let body = at;
        for line in lines.by_ref() {
            let end = at;
            at += line.len();
            if Fence::of(line).is_some_and(|found| found.closes(&open)) {
                return Some(Part::Block {
                    before: &text[..start],
                    info: open.info,
                    body: &text[body..end],
                });
            }
        }
        Some(Part::Unclosed)
    })
}

/// A line that opens or closes a block.
struct Fence<'a> {
    mark: char,
    length: usize,
    info: &'a str,
}

impl<'a> Fence<'a> {
    fn of(line: &'a str) -> Option<Self> {
        let shown = line.trim_start_matches(' ');
        // Four spaces make it an indented block's own text.
        if line.len() - shown.len() > 3 {
            return None;
        }
        let mark = shown.chars().next().filter(|it| matches!(it, '`' | '~'))?;
        let info = shown.trim_start_matches(mark);
        let length = shown.len() - info.len();
        let info = info.trim();
        let opens = length >= 3 && !(mark == '`' && info.contains('`'));
        opens.then_some(Self { mark, length, info })
    }

    fn closes(&self, opened: &Fence<'_>) -> bool {
        self.mark == opened.mark && self.length >= opened.length && self.info.is_empty()
    }
}
