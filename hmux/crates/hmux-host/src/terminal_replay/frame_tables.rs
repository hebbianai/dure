//! The tables of one viewport frame: every distinct grapheme, style and link
//! once, within the entries the protocol allows. A frame with more than that
//! would be refused whole, so what no place is left for is shown plainly
//! instead: a character as U+FFFD, a style as the default one, a link not at
//! all.

use std::collections::HashMap;
use std::hash::Hash;

use terminal_state_protocol::{
    CellStyle, Grapheme, Hyperlink, MAX_TABLE_ENTRIES, TerminalTables, UnderlineKind,
};

/// U+FFFD in each width a cell can have.
const GRAPHEME_FALLBACKS: usize = 3;
const STYLE_FALLBACKS: usize = 1;

#[derive(Default)]
pub(super) struct FrameTables {
    graphemes: Table<Grapheme>,
    styles: Table<CellStyle>,
    hyperlinks: Table<Hyperlink>,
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
            .unwrap_or_else(|| self.styles.index(&default_style()))
    }

    /// The index a style names its link by: 0 is no link, so entries count
    /// from 1.
    pub(super) fn hyperlink(&mut self, hyperlink: &Hyperlink) -> u32 {
        self.hyperlinks
            .index_below(hyperlink, MAX_TABLE_ENTRIES)
            .map_or(0, |index| index + 1)
    }

    pub(super) fn finish(mut self) -> TerminalTables {
        if self.graphemes.values.is_empty() {
            self.graphemes.index(&Grapheme {
                text: String::new(),
                display_width: 0,
            });
        }
        if self.styles.values.is_empty() {
            self.styles.index(&default_style());
        }
        TerminalTables {
            graphemes: self.graphemes.values,
            styles: self.styles.values,
            hyperlinks: self.hyperlinks.values,
        }
    }
}

pub(super) fn default_style() -> CellStyle {
    CellStyle {
        underline: UnderlineKind::None as i32,
        ..CellStyle::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    flags: n as u64 + 2,
                    ..default_style()
                }),
                tables.hyperlink(&Hyperlink {
                    uri: format!("https://example.invalid/{n}"),
                    params: String::new(),
                }),
            );
        }
        let again = tables.style(&CellStyle {
            flags: 1,
            ..default_style()
        });
        let tables = tables.finish();

        assert_eq!(first, again, "a style that has a place keeps it");
        assert!(tables.graphemes.len() <= MAX_TABLE_ENTRIES);
        assert_eq!(tables.styles.len(), MAX_TABLE_ENTRIES);
        assert_eq!(tables.hyperlinks.len(), MAX_TABLE_ENTRIES);
        assert_eq!(tables.graphemes[last.0 as usize].text, "\u{fffd}");
        assert!(tables.styles[last.1 as usize] == default_style());
        assert_eq!(last.2, 0);
    }
}
