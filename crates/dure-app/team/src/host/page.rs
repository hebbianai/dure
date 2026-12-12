//! What one page of an answer holds (D0 9.5): the host keeps the bound of a
//! page itself, and fills one only until the next item would pass it.

use serde::Serialize;

use super::Refusal;
use crate::wire::written_bytes;

/// The most bytes the items of one page are written in. With the rest of the
/// page and the frame around it, that is far within the bound of a page's frame.
pub const MAX_PAGE_BYTES: usize = 1023 * 1024;

/// The most items one page of an answer or a watch holds: a limit above it is
/// taken as it. Fifty bound what one request makes the host read and check,
/// whatever their bytes.
pub const MAX_PAGE_ITEMS: usize = 50;

/// The limit a page is filled to, of the one asked for.
pub(super) fn page_limit(asked: usize) -> usize {
    asked.clamp(1, MAX_PAGE_ITEMS)
}

/// What fills one page: items while there are fewer than its limit and the next
/// is written, with a byte between two, within [`MAX_PAGE_BYTES`] of those
/// before it.
pub(super) struct Filling {
    limit: usize,
    items: usize,
    bytes: usize,
}

impl Filling {
    pub(super) fn up_to(limit: usize) -> Self {
        Self {
            limit,
            items: 0,
            bytes: 0,
        }
    }

    /// Whether `item` comes on the page, after those that did. One that does
    /// not fit on a page by itself fits on none: it is too large.
    pub(super) fn takes<T: Serialize>(&mut self, item: &T) -> Result<bool, Refusal> {
        let bytes = self.bytes.saturating_add(written_bytes(item) + 1);
        if self.items < self.limit && bytes <= MAX_PAGE_BYTES {
            self.items += 1;
            self.bytes = bytes;
            Ok(true)
        } else if self.items == 0 {
            Err(Refusal::TooLarge)
        } else {
            Ok(false)
        }
    }

    /// The first of `items` that come on the page, in their order.
    pub(super) fn fill<T: Serialize>(
        &mut self,
        items: impl IntoIterator<Item = T>,
    ) -> Result<Vec<T>, Refusal> {
        let mut filled = Vec::new();
        for item in items {
            if !self.takes(&item)? {
                break;
            }
            filled.push(item);
        }
        Ok(filled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_holds_its_limit_and_its_bytes() {
        let mut filling = Filling::up_to(2);
        assert_eq!(filling.fill(["a", "b", "c"]), Ok(vec!["a", "b"]));
        // Written with its quotes, and a byte after each.
        let most = "x".repeat(MAX_PAGE_BYTES / 2 - 4);
        let mut filling = Filling::up_to(10);
        let three = [most.clone(), most.clone(), most];
        assert_eq!(filling.fill(three).map(|it| it.len()), Ok(2));
        let mut filling = Filling::up_to(10);
        let fits = "x".repeat(MAX_PAGE_BYTES - 3);
        assert_eq!(filling.fill([fits]).map(|it| it.len()), Ok(1));
    }

    #[test]
    fn what_fits_on_no_page_is_too_large() {
        let mut filling = Filling::up_to(10);
        let larger = "x".repeat(MAX_PAGE_BYTES - 2);
        assert_eq!(filling.fill([larger]), Err(Refusal::TooLarge));
        // After another, it waits for the next page.
        let mut filling = Filling::up_to(10);
        let larger = "x".repeat(MAX_PAGE_BYTES - 2);
        let filled = filling.fill(["a".to_string(), larger]);
        assert_eq!(filled, Ok(vec!["a".to_string()]));
    }
}
