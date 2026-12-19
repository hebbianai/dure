//! The tables of one viewport frame: every distinct grapheme, style and link
//! once, within the entries the protocol allows. A frame with more than that
//! would be refused whole, and a part that can't be sent goes, never the view.
//! So what no place is left for is shown plainly: a character as U+FFFD, a
//! style as the default one (hidden text stays hidden), a link not at all.

use std::collections::HashMap;
use std::hash::Hash;

use terminal_state_protocol::{
    CellStyle, Grapheme, Hyperlink, MAX_TABLE_ENTRIES, TerminalTables, plain_style,
};

/// U+FFFD in each width a cell can have.
const GRAPHEME_FALLBACKS: usize = 3;
/// The default style, shown and hidden.
const STYLE_FALLBACKS: usize = 2;

#[derive(Default)]
pub(super) struct FrameTables {
    graphemes: Table<Grapheme>,
    styles: Table<CellStyle>,
    hyperlinks: Table<Hyperlink>,
    /// Something had no place and is shown plainly.
    reduced: bool,
}

struct Table<T> {
    values: Vec<T>,
    indices: HashMap<T, u32>,
}

impl<T> Default for Table<T> {
    fn default() -> Self {
        Self {
            values: Vec::new(),
            indices: HashMap::new(),
        }
    }
}

impl<T: Clone + Eq + Hash> Table<T> {
    fn index(&mut self, value: &T) -> u32 {
        self.indices.get(value).copied().unwrap_or_else(|| {
            let index = self.values.len() as u32;
            self.values.push(value.clone());
            self.indices.insert(value.clone(), index);
            index
        })
    }

    /// The value's entry, unless it needs a new one and `limit` are taken.
    fn index_below(&mut self, value: &T, limit: usize) -> Option<u32> {
        (self.values.len() < limit || self.indices.contains_key(value)).then(|| self.index(value))
    }
}

impl FrameTables {
    pub(super) fn grapheme(&mut self, grapheme: &Grapheme) -> u32 {
        self.graphemes
            .index_below(grapheme, MAX_TABLE_ENTRIES - GRAPHEME_FALLBACKS)
            .unwrap_or_else(|| {
                self.reduced = true;
                let text = if grapheme.text.is_empty() {
                    ""
                } else {
                    "\u{fffd}"
                };
                self.graphemes.index(&Grapheme {
                    text: text.to_string(),
                    display_width: grapheme.display_width,
                })
            })
    }

    pub(super) fn style(&mut self, style: &CellStyle) -> u32 {
        self.styles
            .index_below(style, MAX_TABLE_ENTRIES - STYLE_FALLBACKS)
            .unwrap_or_else(|| {
                self.reduced = true;
                self.styles.index(&plain_style(style))
            })
    }

    /// The index a style names its link by: 0 is no link, so entries count
    /// from 1.
    pub(super) fn hyperlink(&mut self, hyperlink: &Hyperlink) -> u32 {
        let Some(index) = self.hyperlinks.index_below(hyperlink, MAX_TABLE_ENTRIES) else {
            self.reduced = true;
            return 0;
        };
        index + 1
    }

    /// The tables, and whether they leave something out.
    pub(super) fn finish(mut self) -> (TerminalTables, bool) {
        if self.graphemes.values.is_empty() {
            self.graphemes.index(&Grapheme {
                text: String::new(),
                display_width: 0,
            });
        }
        if self.styles.values.is_empty() {
            self.styles.index(&default_style());
        }
        let tables = TerminalTables {
            graphemes: self.graphemes.values,
            styles: self.styles.values,
            hyperlinks: self.hyperlinks.values,
        };
        (tables, self.reduced)
    }
}

pub(super) fn default_style() -> CellStyle {
    plain_style(&CellStyle::default())
}

#[cfg(test)]
mod tests {
    use terminal_state_protocol::{ColorKind, TerminalColor, UnderlineKind};

    use super::*;

    const INVISIBLE: u64 = 1 << 5;

    #[test]
    fn a_frame_never_has_more_entries_than_the_protocol_allows() {
        let mut tables = FrameTables::default();
        let first = tables.style(&CellStyle {
            flags: 1,
            ..default_style()
        });
        let mut last = (0, 0, 0);
        for n in 0..MAX_TABLE_ENTRIES + 100 {
            last = (
                tables.grapheme(&Grapheme {
                    text: format!("{n}"),
                    display_width: 1 + (n % 2) as u32,
                }),
                tables.style(&CellStyle {
                    foreground: Some(TerminalColor {
                        kind: ColorKind::Rgb as i32,
                        value: n as u32,
                    }),
                    ..default_style()
                }),
                tables.hyperlink(&Hyperlink {
                    uri: format!("https://example.invalid/{n}"),
                    params: String::new(),
                }),
            );
        }
        let hidden = tables.style(&CellStyle {
            flags: INVISIBLE,
            underline: UnderlineKind::Curly as i32,
            ..default_style()
        });
        let again = tables.style(&CellStyle {
            flags: 1,
            ..default_style()
        });
        let (tables, reduced) = tables.finish();

        assert!(reduced, "the frame says that it leaves something out");
        assert_eq!(first, again, "a style that has a place keeps it");
        assert!(tables.graphemes.len() <= MAX_TABLE_ENTRIES);
        assert_eq!(tables.styles.len(), MAX_TABLE_ENTRIES);
        assert_eq!(tables.hyperlinks.len(), MAX_TABLE_ENTRIES);
        assert_eq!(tables.graphemes[last.0 as usize].text, "\u{fffd}");
        assert!(tables.styles[last.1 as usize] == default_style());
        assert!(
            tables.styles[hidden as usize]
                == CellStyle {
                    flags: INVISIBLE,
                    ..default_style()
                }
        );
        assert_eq!(last.2, 0);
    }
}
