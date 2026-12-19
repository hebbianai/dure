//! How many cells a terminal may have for its Host to show it, for the Hosts
//! that show only so many (#2522).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use hmux_client::{smaller_terminal_cells, OLDER_HOST_TERMINAL_CELLS};

/// By terminal epoch, so a session started again has none. Kept for as long as
/// the app runs, for every pane that shows the terminal next: one that asked
/// for its full size again would lose the view first.
#[derive(Clone, Debug, Default)]
pub(super) struct TerminalCellLimits(Arc<Mutex<HashMap<String, u32>>>);

impl TerminalCellLimits {
    /// This terminal's limit, after an attach that found `found`. The lowest
    /// one found stays.
    pub(super) fn after_attach(&self, terminal_epoch: &str, found: Option<u32>) -> Option<u32> {
        let mut limits = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let known = limits.get(terminal_epoch).copied();
        let limit = known.into_iter().chain(found).min()?;
        limits.insert(terminal_epoch.to_string(), limit);
        Some(limit)
    }

    /// An open view of `cells` closed for its size; `told` is the limit it
    /// knew. The next attach may be let in all the same: with another pane on
    /// the terminal the Host goes back to that pane's size, and what filled
    /// the screen may be gone. So the limit is set here, and lowered when a
    /// view that kept to it closed too.
    pub(super) fn after_size_close(&self, terminal_epoch: &str, cells: u32, told: Option<u32>) {
        let found = match told {
            None => Some(OLDER_HOST_TERMINAL_CELLS),
            // Views that close together lower the limit once.
            Some(told) if self.after_attach(terminal_epoch, None) == Some(told) => {
                smaller_terminal_cells(cells, told)
            }
            Some(_) => None,
        };
        self.after_attach(terminal_epoch, found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_later_pane_learns_how_large_a_terminal_may_be() {
        let limits = TerminalCellLimits::default();
        let another_pane = limits.clone();

        assert_eq!(limits.after_attach("terminal-1", None), None);
        assert_eq!(limits.after_attach("terminal-1", Some(80_000)), Some(80_000));
        assert_eq!(another_pane.after_attach("terminal-1", None), Some(80_000));
        assert_eq!(limits.after_attach("terminal-1", Some(40_000)), Some(40_000));
        // Two panes that came back at once: the larger limit never wins.
        assert_eq!(another_pane.after_attach("terminal-1", Some(80_000)), Some(40_000));
        // A session started again has a new epoch, on a Host that shows it all.
        assert_eq!(limits.after_attach("terminal-2", None), None);
    }

    #[test]
    fn a_view_closed_for_its_size_sets_the_limit_for_an_attach_that_is_let_in() {
        let limits = TerminalCellLimits::default();

        // Two panes lose their view at once.
        limits.after_size_close("terminal-1", 788 * 137, None);
        limits.after_size_close("terminal-1", 788 * 100, None);
        assert_eq!(limits.after_attach("terminal-1", None), Some(80_000));
    }

    #[test]
    fn a_view_that_kept_to_the_limit_and_closed_lowers_it() {
        let limits = TerminalCellLimits::default();
        limits.after_size_close("terminal-1", 500 * 137, None);

        limits.after_size_close("terminal-1", 500 * 137, Some(80_000));
        assert_eq!(limits.after_attach("terminal-1", None), Some(34_250));
        // The other pane closed with it and knew the same limit.
        limits.after_size_close("terminal-1", 500 * 137, Some(80_000));
        assert_eq!(limits.after_attach("terminal-1", None), Some(34_250));
        // A terminal this small is not closed for its size alone.
        limits.after_size_close("terminal-1", 250 * 137, Some(34_250));
        assert_eq!(limits.after_attach("terminal-1", None), Some(34_250));
    }
}
