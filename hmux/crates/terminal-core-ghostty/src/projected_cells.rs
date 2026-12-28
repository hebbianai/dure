//! The cells of one projected screen. Every distinct text, style and link
//! address is kept once and a cell only points to them, so the size of a
//! screen follows its grid and not how much each cell carries.
//!
//! The rule for everything a program can print: **a part that can't be kept or
//! sent goes, never the view.** A cell always keeps its place and its first
//! character. A link, a color or a long text is left out when it isn't valid
//! or when its total limit here is used up.

use std::collections::HashMap;
use std::sync::Arc;

/// Bytes of text longer than one character (emoji sequences, combining marks)
/// one projection keeps.
pub const PROJECTED_LONG_TEXT_BYTES: usize = 256 * 1024;
/// Bytes of link addresses one projection keeps.
pub const PROJECTED_LINK_BYTES: usize = 1024 * 1024;
/// The longest text and link address the protocol takes for one cell.
const MAX_TEXT_BYTES: usize = 1024;
const MAX_LINK_BYTES: usize = 4096;
/// The style flag for text a program hides (`SGR 8`). It outlives every
/// other part of a style, so leaving colors out never uncovers that text.
pub const PROJECTED_INVISIBLE: u16 = 1 << 5;

/// Texts other than single ASCII characters, which always have a place.
const MAX_TEXTS: usize = 32 * 1024;
const MAX_STYLES: usize = 64 * 1024;
const MAX_LINKS: usize = 16 * 1024;
/// Shown for a character no table entry is left for.
const REPLACEMENT: &str = "\u{fffd}";
const ASCII: usize = 128;
/// No projected text has this index; tables hold far fewer entries.
const UNSET: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ProjectedColor {
    #[default]
    Default,
    Palette(u8),
    /// Red, green, blue.
    Rgb(u8, u8, u8),
}

/// How a cell is drawn.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ProjectedStyle {
    pub foreground: ProjectedColor,
    pub background: ProjectedColor,
    pub underline_color: ProjectedColor,
    pub flags: u16,
    pub underline: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectedCell {
    text: u32,
    style: u32,
    pub width: u8,
    /// A limit here left out a part of what this cell shows. A part that isn't
    /// valid, such as a link that is no text, doesn't count: nothing can show
    /// that.
    pub reduced: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectedRow {
    pub wraps: bool,
    pub continues: bool,
    /// The last cell is the blank left where a wide character didn't fit. It
    /// holds nothing of the line, and the engine's cell offsets don't count it.
    pub spacer_head: bool,
    pub cells: Vec<ProjectedCell>,
}

/// The texts, styles and link addresses the cells of one projection point to.
/// Entry 0 is the empty text, the default style and no link.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectedTables {
    texts: Vec<Arc<str>>,
    styles: Vec<LinkedStyle>,
    links: Vec<Arc<str>>,
}

/// A style and the link its cells open, which a frame also keeps together.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
struct LinkedStyle {
    style: ProjectedStyle,
    link: u32,
}

impl ProjectedCell {
    /// The cell a row is filled up with after its last character.
    pub const BLANK: Self = Self {
        text: 0,
        style: 0,
        width: 1,
        reduced: false,
    };

    #[must_use]
    pub fn text_index(&self) -> usize {
        self.text as usize
    }

    #[must_use]
    pub fn style_index(&self) -> usize {
        self.style as usize
    }
}

impl ProjectedTables {
    #[must_use]
    pub fn text(&self, cell: &ProjectedCell) -> &str {
        &self.texts[cell.text_index()]
    }

    #[must_use]
    pub fn style(&self, cell: &ProjectedCell) -> &ProjectedStyle {
        &self.styles[cell.style_index()].style
    }

    /// The address a cell links to; empty for none.
    #[must_use]
    pub fn link(&self, cell: &ProjectedCell) -> &str {
        &self.links[self.styles[cell.style_index()].link as usize]
    }

    #[must_use]
    pub fn text_count(&self) -> usize {
        self.texts.len()
    }

    #[must_use]
    pub fn style_count(&self) -> usize {
        self.styles.len()
    }

    #[must_use]
    pub fn link_count(&self) -> usize {
        self.links.len()
    }
}

/// Collects one projection's tables while its cells are read.
pub struct ProjectedTablesBuilder {
    tables: ProjectedTables,
    ascii: [u32; ASCII],
    replacement: u32,
    text_indices: HashMap<Arc<str>, u32>,
    style_indices: HashMap<LinkedStyle, u32>,
    link_indices: HashMap<Arc<str>, u32>,
    /// Neighbours usually share a style and a link, so both are tried first.
    last_style: u32,
    last_link: u32,
    long_text_bytes: usize,
    link_bytes: usize,
    table_bytes: usize,
    /// The current cell loses a part to a limit.
    reduced: bool,
}

impl Default for ProjectedTablesBuilder {
    fn default() -> Self {
        let empty: Arc<str> = Arc::from("");
        Self {
            tables: ProjectedTables {
                texts: vec![Arc::clone(&empty)],
                styles: vec![LinkedStyle::default()],
                links: vec![empty],
            },
            ascii: [UNSET; ASCII],
            replacement: UNSET,
            text_indices: HashMap::new(),
            style_indices: HashMap::from([(LinkedStyle::default(), 0)]),
            link_indices: HashMap::new(),
            last_style: 0,
            last_link: 0,
            long_text_bytes: 0,
            link_bytes: 0,
            table_bytes: 0,
            reduced: false,
        }
    }
}

impl ProjectedTablesBuilder {
    /// One cell, and the address it links to, if any. Takes whatever the
    /// terminal holds and never refuses it.
    pub fn cell(
        &mut self,
        text: &str,
        width: u8,
        style: ProjectedStyle,
        link: &str,
    ) -> ProjectedCell {
        self.reduced = false;
        let link = self.link(link);
        let text = self.text(text);
        let style = self.style(LinkedStyle { style, link });
        ProjectedCell {
            text,
            style,
            width,
            reduced: self.reduced,
        }
    }

    /// The entries and text of the tables so far. Lookup maps and allocation
    /// overhead, which last only while the cells are read, aren't counted.
    #[must_use]
    pub fn table_bytes(&self) -> usize {
        self.table_bytes
    }

    #[must_use]
    pub fn finish(self) -> ProjectedTables {
        self.tables
    }

    fn text(&mut self, text: &str) -> u32 {
        match text.as_bytes() {
            [] => 0,
            [byte] if byte.is_ascii() => {
                let slot = usize::from(*byte);
                if self.ascii[slot] == UNSET {
                    self.ascii[slot] = self.push_text(Arc::from(text));
                }
                self.ascii[slot]
            }
            _ => self.shared_text(text),
        }
    }

    fn shared_text(&mut self, text: &str) -> u32 {
        if let Some(index) = self.text_indices.get(text) {
            return *index;
        }
        let mut characters = text.char_indices();
        characters.next();
        let first_character_end = characters.next().map(|(end, _)| end);
        if self.text_indices.len() >= MAX_TEXTS
            || text.len() > MAX_TEXT_BYTES
            || first_character_end.is_some()
                && self.long_text_bytes + text.len() > PROJECTED_LONG_TEXT_BYTES
        {
            self.reduced = true;
            return match first_character_end {
                Some(end) => self.text(&text[..end]),
                None => self.replacement(),
            };
        }
        if first_character_end.is_some() {
            self.long_text_bytes += text.len();
        }
        let text: Arc<str> = Arc::from(text);
        let index = self.push_text(Arc::clone(&text));
        self.text_indices.insert(text, index);
        index
    }

    fn replacement(&mut self) -> u32 {
        if self.replacement == UNSET {
            self.replacement = self.push_text(Arc::from(REPLACEMENT));
        }
        self.replacement
    }

    fn push_text(&mut self, text: Arc<str>) -> u32 {
        let index = self.tables.texts.len() as u32;
        self.table_bytes += size_of::<Arc<str>>() + text.len();
        self.tables.texts.push(text);
        index
    }

    fn link(&mut self, address: &str) -> u32 {
        if address.is_empty() {
            return 0;
        }
        if address.len() > MAX_LINK_BYTES {
            self.reduced = true;
            return 0;
        }
        if &*self.tables.links[self.last_link as usize] == address {
            return self.last_link;
        }
        let index = match self.link_indices.get(address) {
            Some(index) => *index,
            None if self.tables.links.len() >= MAX_LINKS
                || self.link_bytes + address.len() > PROJECTED_LINK_BYTES =>
            {
                self.reduced = true;
                return 0;
            }
            None => {
                let index = self.tables.links.len() as u32;
                let address: Arc<str> = Arc::from(address);
                self.link_bytes += address.len();
                self.table_bytes += size_of::<Arc<str>>() + address.len();
                self.tables.links.push(Arc::clone(&address));
                self.link_indices.insert(address, index);
                index
            }
        };
        self.last_link = index;
        index
    }

    fn style(&mut self, style: LinkedStyle) -> u32 {
        if self.tables.styles[self.last_style as usize] == style {
            return self.last_style;
        }
        let index = match self.style_indices.get(&style) {
            Some(index) => *index,
            // The last place is for hidden text, the first for all other.
            None if self.tables.styles.len() >= MAX_STYLES - 1 => {
                self.reduced = true;
                let hidden = LinkedStyle {
                    style: ProjectedStyle {
                        flags: style.style.flags & PROJECTED_INVISIBLE,
                        ..ProjectedStyle::default()
                    },
                    link: 0,
                };
                match self.style_indices.get(&hidden) {
                    Some(index) => *index,
                    None => self.push_style(hidden),
                }
            }
            None => self.push_style(style),
        };
        self.last_style = index;
        index
    }

    fn push_style(&mut self, style: LinkedStyle) -> u32 {
        let index = self.tables.styles.len() as u32;
        self.table_bytes += size_of::<LinkedStyle>();
        self.tables.styles.push(style);
        self.style_indices.insert(style, index);
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The largest grid a terminal may have.
    const LARGEST_GRID: usize = 256 * 1024;

    fn colored(n: usize) -> ProjectedStyle {
        ProjectedStyle {
            foreground: ProjectedColor::Rgb(n as u8, (n >> 8) as u8, (n >> 16) as u8),
            ..ProjectedStyle::default()
        }
    }

    /// A character followed by `marks` combining marks, different for every `n`.
    fn marked(n: usize, marks: usize) -> String {
        let mut text = String::from("e");
        let mut rest = n;
        for _ in 0..marks {
            text.push(char::from_u32(0x300 + (rest % 64) as u32).unwrap());
            rest /= 64;
        }
        text
    }

    #[test]
    fn equal_texts_styles_and_links_are_kept_once() {
        let mut builder = ProjectedTablesBuilder::default();
        let cells = (0..1_000)
            .map(|_| builder.cell("가", 2, colored(7), "https://example.invalid/a"))
            .collect::<Vec<_>>();
        let plain = builder.cell("a", 1, ProjectedStyle::default(), "");
        let blank = builder.cell("", 1, ProjectedStyle::default(), "");
        let tables = builder.finish();

        assert!(cells.iter().all(|cell| *cell == cells[0]));
        assert_eq!(tables.text(&cells[0]), "가");
        assert_eq!(*tables.style(&cells[0]), colored(7));
        assert_eq!(tables.link(&cells[0]), "https://example.invalid/a");
        assert_eq!(tables.text(&plain), "a");
        assert_eq!(tables.link(&plain), "");
        assert_eq!((blank.text_index(), blank.style_index()), (0, 0));
        assert_eq!(
            (
                tables.text_count(),
                tables.style_count(),
                tables.link_count()
            ),
            (3, 2, 2)
        );
        assert!(![cells[0], plain, blank].iter().any(|cell| cell.reduced));
    }

    #[test]
    fn a_cell_costs_twelve_bytes() {
        assert_eq!(size_of::<ProjectedCell>(), 12);
        assert_eq!(size_of::<LinkedStyle>(), 24);
    }

    #[test]
    fn links_past_the_total_go_and_the_text_stays() {
        let mut builder = ProjectedTablesBuilder::default();
        let address = |n: usize| format!("https://example.invalid/{n:06}/{}", "a".repeat(1_990));
        let cells = (0..1_000)
            .map(|n| builder.cell("x", 1, colored(n), &address(n)))
            .collect::<Vec<_>>();
        let tables = builder.finish();

        assert!(cells.iter().all(|cell| tables.text(cell) == "x"));
        assert!(
            cells
                .iter()
                .enumerate()
                .all(|(n, cell)| *tables.style(cell) == colored(n))
        );
        let linked = cells
            .iter()
            .filter(|cell| !tables.link(cell).is_empty())
            .count();
        assert_eq!(linked, PROJECTED_LINK_BYTES / address(0).len());
        assert_eq!(tables.link(&cells[0]), address(0));
        assert!(
            cells
                .iter()
                .all(|cell| cell.reduced == tables.link(cell).is_empty())
        );
    }

    #[test]
    fn long_texts_past_the_total_keep_their_first_character() {
        let mut builder = ProjectedTablesBuilder::default();
        let cells = (0..2_000)
            .map(|n| builder.cell(&marked(n, 500), 1, ProjectedStyle::default(), ""))
            .collect::<Vec<_>>();
        let tables = builder.finish();

        let whole = cells
            .iter()
            .filter(|cell| tables.text(cell).len() > 1)
            .count();
        assert_eq!(whole, PROJECTED_LONG_TEXT_BYTES / marked(0, 500).len());
        assert_eq!(tables.text(&cells[0]), marked(0, 500));
        assert_eq!(tables.text(&cells[1_999]), "e");
        assert!(
            cells
                .iter()
                .all(|cell| cell.reduced == (tables.text(cell) == "e"))
        );
    }

    #[test]
    fn a_character_without_a_table_entry_shows_the_replacement() {
        let mut builder = ProjectedTablesBuilder::default();
        let characters = (0x4e00..=0x10_ffff_u32)
            .filter_map(char::from_u32)
            .take(MAX_TEXTS + 10)
            .collect::<Vec<_>>();
        let cells = characters
            .iter()
            .map(|character| {
                builder.cell(
                    character.encode_utf8(&mut [0; 4]),
                    2,
                    ProjectedStyle::default(),
                    "",
                )
            })
            .collect::<Vec<_>>();
        let again = builder.cell("一", 2, ProjectedStyle::default(), "");
        let ascii = builder.cell("a", 1, ProjectedStyle::default(), "");
        let marked = builder.cell("e\u{301}", 1, ProjectedStyle::default(), "");
        let tables = builder.finish();

        assert_eq!(tables.text(&ascii), "a");
        assert_eq!(tables.text(&marked), "e");
        assert_eq!(tables.text(&cells[0]), "一");
        assert_eq!(again, cells[0]);
        assert_eq!(tables.text(cells.last().unwrap()), REPLACEMENT);
        assert!(cells.last().unwrap().reduced && marked.reduced);
        assert!(
            !ascii.reduced && !again.reduced,
            "nothing of these is missing"
        );
    }

    #[test]
    fn text_a_program_hides_stays_hidden_without_a_place_for_its_style() {
        let mut builder = ProjectedTablesBuilder::default();
        for n in 1..=MAX_STYLES {
            builder.cell("x", 1, colored(n), "");
        }
        let hidden = builder.cell(
            "x",
            1,
            ProjectedStyle {
                flags: PROJECTED_INVISIBLE | 1,
                ..colored(MAX_STYLES + 1)
            },
            "",
        );
        let shown = builder.cell("x", 1, colored(MAX_STYLES + 2), "");
        let tables = builder.finish();

        assert_eq!(tables.style_count(), MAX_STYLES);
        assert_eq!(tables.style(&hidden).flags, PROJECTED_INVISIBLE);
        assert_eq!(*tables.style(&shown), ProjectedStyle::default());
        assert!(hidden.reduced && shown.reduced);
    }

    #[test]
    fn a_text_or_link_too_long_for_the_protocol_goes_alone() {
        let mut builder = ProjectedTablesBuilder::default();
        let cell = builder.cell(
            &marked(1, MAX_TEXT_BYTES),
            1,
            colored(3),
            &"a".repeat(MAX_LINK_BYTES + 1),
        );
        let link = builder.cell("x", 1, colored(3), &"a".repeat(MAX_LINK_BYTES + 1));
        let tables = builder.finish();

        assert_eq!(tables.text(&cell), "e");
        assert_eq!(*tables.style(&cell), colored(3));
        assert_eq!(tables.link(&cell), "");
        assert_eq!(tables.text(&link), "x");
        assert!(cell.reduced && link.reduced);
    }

    /// Two such screens (the current rows and the oldest ones the Host keeps)
    /// fit the 16 MiB the Host spends on one view, so no view is refused.
    #[test]
    fn the_largest_screen_at_every_limit_stays_under_seven_mebibytes() {
        let mut builder = ProjectedTablesBuilder::default();
        for n in 0..LARGEST_GRID {
            let address = format!("https://example.invalid/{n:06}/{}", "a".repeat(1_990));
            let short = format!("x:{n}");
            // Long addresses first use up the bytes; short ones the places.
            let link = if n % 2 == 0 { &short } else { &address };
            builder.cell(&marked(n, 4), 1, colored(n), link);
        }
        let cells = LARGEST_GRID * size_of::<ProjectedCell>();
        assert!(
            builder.table_bytes() + cells < 7 * 1024 * 1024,
            "tables {} cells {cells}",
            builder.table_bytes()
        );
    }
}
