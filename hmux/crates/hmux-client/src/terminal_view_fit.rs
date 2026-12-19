//! Attaches to a terminal that is larger than its Host can show.
//!
//! Hosts started before #2522 was fixed refuse every view of a terminal that
//! needs more memory than they spend on one. Nothing is wrong with the
//! terminal, and the Host still takes a new size from a client without a view.
//! So a refused writer makes the terminal smaller and attaches again, and tells
//! its caller how large the terminal may be from now on.

use crate::local_session::resize_before;
use crate::{ClientError, LocalConnection, TerminalSurfaceAttachment};
use std::time::{Duration, Instant};

/// How many cells those Hosts show in nearly every case. They spend 16 MiB on
/// a view, 88 bytes and the text on each cell, and copy two screens once there
/// is history: this leaves room for emoji and some links.
pub const OLDER_HOST_TERMINAL_CELLS: u32 = 80_000;
/// The size isn't why a smaller terminal is refused.
const LEAST_CELL_LIMIT: u32 = 20_000;
/// Width goes first, down to this: lines end long before it, and the height
/// holds what a person came to read.
const KEPT_COLUMNS: u32 = 200;
const RESIZE_TIMEOUT: Duration = Duration::from_secs(6);

/// A view, and how many cells the terminal may have to keep it. `None` while
/// the Host showed the terminal as it was.
pub struct FittedTerminalSurface {
    pub surface: TerminalSurfaceAttachment,
    pub cell_limit: Option<u32>,
}

impl ClientError {
    /// True when the Host refused a view only because this terminal is too
    /// large for it. It closes an open view as it does for any other used-up
    /// resource, and answers an attach as it does for any other view it can't
    /// prepare, so only the message tells. The Hosts this is for are released:
    /// their wording is final.
    #[must_use]
    pub fn is_terminal_too_large_to_show(&self) -> bool {
        let (code, message) = match self {
            Self::HostRefused { message, .. } | Self::RelayedFailure { message, .. } => {
                (self.code(), message)
            }
            _ => return false,
        };
        match code {
            "hmux_resource_limit" => message.contains("complete viewport requires"),
            "hmux_transport_closed" => message
                .split_once("the initial terminal viewport: ")
                .is_some_and(|(_, reason)| {
                    reason.starts_with("terminal viewport capture requires")
                        || reason.starts_with("terminal state frame is")
                }),
            _ => false,
        }
    }
}

/// Runs `attach`, and as long as the Host finds the terminal too large, makes
/// it smaller through a connection from `connect_writer` and attaches again.
///
/// When that can't help, the Host's own refusal is the answer.
pub fn attach_fitted_terminal_surface<E>(
    mut attach: impl FnMut() -> Result<TerminalSurfaceAttachment, E>,
    mut connect_writer: impl FnMut() -> Result<LocalConnection, E>,
    client_error: impl Fn(&E) -> Option<&ClientError>,
) -> Result<FittedTerminalSurface, E> {
    let mut cell_limit = None;
    loop {
        let refusal = match attach() {
            Ok(surface) => {
                return Ok(FittedTerminalSurface {
                    surface,
                    cell_limit,
                });
            }
            Err(refusal) => refusal,
        };
        if !client_error(&refusal).is_some_and(ClientError::is_terminal_too_large_to_show) {
            return Err(refusal);
        }
        let Ok(mut writer) = connect_writer() else {
            return Err(refusal);
        };
        match make_smaller(&mut writer, cell_limit) {
            Ok(Some(limit)) => cell_limit = Some(limit),
            Ok(None) | Err(_) => return Err(refusal),
        }
    }
}

/// Makes the terminal one step smaller than `tried` and returns the cells it
/// may have now, or `None` when the size can't be the reason any more.
fn make_smaller(
    writer: &mut LocalConnection,
    tried: Option<u32>,
) -> Result<Option<u32>, ClientError> {
    let screen = writer.require_initial_snapshot()?;
    let (columns, rows) = (u32::from(screen.columns), u32::from(screen.rows));
    let Some(limit) = next_cell_limit(columns * rows, tried) else {
        return Ok(None);
    };
    if columns * rows > limit {
        let (columns, rows) = fitted_grid(columns, rows, limit);
        resize_before(writer, rows, columns, Instant::now() + RESIZE_TIMEOUT)?;
    }
    Ok(Some(limit))
}

/// The first step never goes below the usual limit, also for a terminal that
/// is smaller already: another pane may have made it so since the refusal, and
/// then the next attach is let in.
fn next_cell_limit(cells: u32, tried: Option<u32>) -> Option<u32> {
    match tried {
        None => Some(OLDER_HOST_TERMINAL_CELLS),
        Some(tried) => smaller_terminal_cells(cells, tried),
    }
}

/// Half of a terminal of `cells` that its Host didn't show within `limit`, or
/// `None` when the size can't be the reason any more.
#[must_use]
pub fn smaller_terminal_cells(cells: u32, limit: u32) -> Option<u32> {
    let half = cells.min(limit) / 2;
    (half >= LEAST_CELL_LIMIT).then_some(half)
}

/// `fitTerminalGrid` in the app gives the pane the same size.
fn fitted_grid(columns: u32, rows: u32, limit: u32) -> (u16, u16) {
    let columns = columns.min((limit / rows).max(KEPT_COLUMNS));
    let rows = rows.min(limit / columns);
    // Both only got smaller, and both were a terminal's size before.
    (columns as u16, rows as u16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HostErrorCode, RetryDirective};

    fn refused(code: HostErrorCode, message: &str) -> ClientError {
        ClientError::HostRefused {
            code,
            message: message.into(),
            retry: RetryDirective::Never,
        }
    }

    #[test]
    fn only_a_view_refused_for_its_size_counts() {
        use HostErrorCode::{ResourceLimit, TransportClosed, UnsupportedCapability};

        // As released Hosts word it: for an open view, then for an attach.
        for (code, message) in [
            (
                ResourceLimit,
                "complete viewport requires more than 16777216 capture bytes",
            ),
            (
                ResourceLimit,
                "complete viewport requires 4194400 encoded bytes, maximum is 4194304",
            ),
            (
                TransportClosed,
                "Hmux could not prepare the initial terminal viewport: \
                 terminal viewport capture requires 16777217 bytes, maximum is 16777216",
            ),
            (
                TransportClosed,
                "Hmux could not prepare the initial terminal viewport: \
                 terminal state frame is 4194400 bytes; maximum is 4194304",
            ),
        ] {
            let error = refused(code, message);
            let relayed = ClientError::RelayedFailure {
                code: error.code().into(),
                message: message.into(),
                retry: RetryDirective::Never,
            };
            assert!(error.is_terminal_too_large_to_show(), "{message}");
            assert!(relayed.is_terminal_too_large_to_show(), "{message}");
        }
        for (code, message) in [
            (
                ResourceLimit,
                "Hmux subscriber output backlog requires snapshot recovery",
            ),
            (
                UnsupportedCapability,
                "complete viewport requires terminal_viewport_multipart_v1 capability",
            ),
            (
                TransportClosed,
                "Hmux could not prepare the initial terminal viewport: \
                 structured terminal projection is inconsistent",
            ),
        ] {
            assert!(
                !refused(code, message).is_terminal_too_large_to_show(),
                "{message}"
            );
        }
    }

    #[test]
    fn a_smaller_terminal_gives_up_width_before_height() {
        assert_eq!(fitted_grid(788, 137, 80_000), (583, 137));
        assert_eq!(fitted_grid(1024, 256, 80_000), (312, 256));
        assert_eq!(fitted_grid(512, 512, 80_000), (200, 400));
        assert_eq!(fitted_grid(120, 40, 80_000), (120, 40));
        // Narrower than the width that is kept: only rows are left to give up.
        assert_eq!(fitted_grid(100, 800, 40_000), (100, 400));
    }

    #[test]
    fn the_steps_end_where_the_size_is_not_the_reason() {
        let steps = |mut cells: u32| {
            let mut limits = Vec::new();
            while let Some(limit) = next_cell_limit(cells, limits.last().copied()) {
                limits.push(limit);
                cells = cells.min(limit);
            }
            limits
        };

        assert_eq!(steps(1024 * 1024), [80_000, 40_000, 20_000]);
        assert_eq!(steps(500 * 137), [80_000, 34_250]);
        assert_eq!(steps(80 * 24), [80_000]);
    }
}
